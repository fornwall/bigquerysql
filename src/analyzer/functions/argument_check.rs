use crate::analyzer::types;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{DateTimestampPart, Type};

use super::matcher::input_argument_type;
use super::message::{argument_debug_string, argument_user_facing_name};

/// A rule on a builtin's arguments that its signatures do not express.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgumentCheck {
    Format,
    /// The argument at this index is a raw key's type, such as `AES_GCM`.
    RawKeyType(u8),
    /// The argument at this index is a keyset key's type, such as `AEAD_AES_GCM_256`.
    KeysetKeyType(u8),
    Collate,
    Equality,
    Ordering,
    Grouping,
    GreatestLeast,
    ArrayConcat,
    PathConcatenation,
    ArrayAgg,
    ArrayIsDistinct,
    DatePart(DatePartUse),
    RangeBucket,
    RangeConstructor,
    /// This many arguments at the start are ranges, and none is an untyped `NULL`.
    RangeArgumentsMustBeTyped(u8),
    ArrayElementEquality,
    /// At least this many arguments, counted before any signature is matched.
    MinimumArguments(u8),
}

/// What a function does with its date part, which decides the parts it takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DatePartUse {
    Truncate,
    LastDay,
    Difference,
    Shift,
    ShiftTime,
    GenerateDates,
    GenerateTimestamps,
}

impl DatePartUse {
    fn supports(self, part: DateTimestampPart, source: &Type) -> bool {
        use DateTimestampPart as P;

        let whole = matches!(part, P::Year | P::Quarter | P::Month | P::Week);
        let calendar = whole
            || matches!(
                part,
                P::IsoYear
                    | P::IsoWeek
                    | P::WeekMonday
                    | P::WeekTuesday
                    | P::WeekWednesday
                    | P::WeekThursday
                    | P::WeekFriday
                    | P::WeekSaturday
            );
        let day = part == P::Day;
        let clock = matches!(
            part,
            P::Hour | P::Minute | P::Second | P::Millisecond | P::Microsecond
        );
        let source_is = |ty| *source == ty;
        match self {
            Self::Truncate => {
                (calendar || day) && !source_is(Type::Time) || clock && !source_is(Type::Date)
            }
            Self::LastDay => calendar,
            Self::Difference => {
                calendar && !source_is(Type::Timestamp) && !source_is(Type::Time)
                    || day && !source_is(Type::Time)
                    || clock && !source_is(Type::Date)
            }
            Self::Shift => {
                whole && !source_is(Type::Timestamp) || day || clock && !source_is(Type::Date)
            }
            Self::ShiftTime => clock,
            Self::GenerateDates => whole || day,
            Self::GenerateTimestamps => day || clock,
        }
    }

    fn check(self, b: BuiltinFunction, args: &[r::Expr]) -> std::result::Result<(), String> {
        let (part, arity) = match self {
            Self::Truncate | Self::LastDay => (args.get(1), None),
            Self::Difference | Self::Shift | Self::ShiftTime => (args.get(2), Some(3)),
            Self::GenerateDates | Self::GenerateTimestamps => (args.get(3), Some(4)),
        };
        if self == Self::GenerateDates && !matches!(args.len(), 2 | 4) {
            let name = b.sql_name();
            return Err(format!(
                "Expected either {name}(start, end) or {name}(start, end, INTERVAL int \
                 [date_part])"
            ));
        }
        let Some(r::Expr::Literal {
            value: r::Value::DatePart(part),
            ..
        }) = part
        else {
            return Ok(());
        };
        if arity.is_some_and(|arity| args.len() != arity)
            || self.supports(*part, input_argument_type(&args[0]))
        {
            return Ok(());
        }
        let mut message = format!(
            "{} does not support the {} date part",
            b.sql_name(),
            part.to_sql()
        );
        if matches!(self, Self::Difference | Self::Shift) {
            message.push_str(" when the argument is ");
            message.push_str(&argument_user_facing_name(&args[0]));
            message.push_str(" type");
        }
        Err(message)
    }
}

impl ArgumentCheck {
    pub(super) fn check(self, b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
        let undefined = |supported: fn(&Type) -> bool| match args
            .iter()
            .find(|arg| !supported(input_argument_type(arg)))
        {
            Some(bad) => Err(Error::no_matching_signature(
                Some(span),
                format!(
                    "{} is not defined for arguments of type {}",
                    comparison_name(b),
                    argument_debug_string(bad)
                ),
            )),
            None => Ok(()),
        };
        let mismatch = match self {
            Self::Format => return super::format::check(args, span),
            Self::RawKeyType(at) => return check_key_type(b, args, span, at, RAW_KEY_TYPES),
            Self::KeysetKeyType(at) => return check_key_type(b, args, span, at, KEYSET_KEY_TYPES),
            Self::Collate => {
                return match args.get(1) {
                    None
                    | Some(r::Expr::Literal {
                        value: r::Value::String(_),
                        has_explicit_type: false,
                        ..
                    }) => Ok(()),
                    Some(_) => Err(Error::invalid_clause_argument(
                        Some(span),
                        "The second argument of COLLATE() must be a string literal",
                    )),
                };
            }
            Self::Equality => return undefined(types::supports_equality),
            Self::Ordering => return undefined(types::supports_ordering),
            Self::Grouping => return undefined(types::supports_grouping),
            Self::GreatestLeast => {
                undefined(types::supports_ordering)?;
                if args.iter().any(|a| matches!(a.ty(), Type::Array(_))) {
                    return Err(Error::feature_not_enabled(
                        Some(span),
                        format!(
                            "{}() on arrays require the FEATURE_ARRAY_GREATEST_LEAST flag",
                            b.sql_name()
                        ),
                    ));
                }
                return Ok(());
            }
            Self::MinimumArguments(minimum) => {
                if args.len() >= usize::from(minimum) {
                    return Ok(());
                }
                return Err(Error::no_matching_signature(
                    Some(span),
                    format!(
                        "Function {}() requires at least {minimum} arguments",
                        b.sql_name()
                    ),
                ));
            }
            Self::RangeConstructor => range_constructor(args)?,
            Self::ArrayConcat => array_concat(args),
            Self::PathConcatenation => path_concatenation(args),
            Self::ArrayAgg => array_agg(args),
            Self::ArrayIsDistinct => array_is_distinct(args),
            Self::DatePart(part_use) => part_use.check(b, args),
            Self::RangeBucket => range_bucket(args),
            Self::RangeArgumentsMustBeTyped(ranges) => range_arguments_must_be_typed(args, ranges),
            Self::ArrayElementEquality => array_element_equality(b, args),
        };
        mismatch.map_err(|message| Error::type_mismatch(Some(span), message))
    }
}

/// What the message for operands that cannot be compared calls the function.
fn comparison_name(b: BuiltinFunction) -> String {
    use BuiltinFunction as F;
    match b {
        F::InternalEqual => "Equality".to_owned(),
        F::InternalNotEqual => "Inequality".to_owned(),
        F::InternalLess | F::InternalLessOrEqual => "Less than".to_owned(),
        F::InternalGreater | F::InternalGreaterOrEqual => "Greater than".to_owned(),
        F::Grouping | F::InternalIsDistinctFrom | F::InternalIsNotDistinctFrom => {
            "Grouping".to_owned()
        }
        _ => b.sql().signature_sql_name(b.name()),
    }
}

/// `Err` with the message of a type mismatch at the call.
type Checked = std::result::Result<(), String>;

fn array_element_equality(b: BuiltinFunction, args: &[r::Expr]) -> Checked {
    for arg in args {
        if let Type::Array(element) = arg.ty()
            && !types::supports_equality(element)
        {
            return Err(format!(
                "{} cannot be used on argument of type {} because the array's element type does \
                 not support equality",
                b.sql_name(),
                arg.ty().short_type_name()
            ));
        }
    }
    Ok(())
}

fn range_constructor(args: &[r::Expr]) -> Result<Checked> {
    if args.len() != 2 {
        return Ok(Err("RANGE() must take exactly two arguments".to_owned()));
    }
    let mut typed = args.iter().filter(|arg| !types::is_untyped_argument(arg));
    let Some(first) = typed.next() else {
        return Ok(Err(
            "at least one of RANGE() arguments must be typed".to_owned()
        ));
    };
    for arg in typed {
        if !arg.ty().equals(first.ty()) || !same_struct_type_instance(first, arg)? {
            return Ok(Err("RANGE() arguments must be of the same type".to_owned()));
        }
    }
    if types::is_untyped_empty_array(first)
        || !matches!(first.ty(), Type::Date | Type::Datetime | Type::Timestamp)
    {
        return Ok(Err(format!(
            "{} is not supported by RANGE()",
            argument_user_facing_name(first)
        )));
    }
    Ok(Ok(()))
}

/// `RANGE` compares `STRUCT` types by identity, not structure: a literal, constructor or cast
/// makes its own type, and only reads of one column share theirs.
fn same_struct_type_instance(a: &r::Expr, b: &r::Expr) -> Result<bool> {
    let makes_own_type = |expr: &r::Expr| {
        matches!(
            expr,
            r::Expr::Literal { .. } | r::Expr::MakeStruct { .. } | r::Expr::Cast { .. }
        )
    };
    if !a.ty().nests_fields() || crate::analyzer::aggregate::same_field_path(a, b) {
        Ok(true)
    } else if makes_own_type(a) || makes_own_type(b) {
        Ok(false)
    } else {
        Err(Error::unsupported(
            "whether two RANGE() arguments read one STRUCT type instance",
        ))
    }
}

fn range_arguments_must_be_typed(args: &[r::Expr], ranges: u8) -> Checked {
    let ranges = args.get(..usize::from(ranges)).unwrap_or_default();
    if ranges.iter().any(types::is_untyped_null) {
        return Err(
            "A literal NULL argument cannot be accepted in place of RANGE. Add a CAST to specify \
             the type like CAST(NULL AS RANGE<DATE>). Range supports DATE, DATETIME, and TIMESTAMP"
                .to_owned(),
        );
    }
    Ok(())
}

fn range_bucket(args: &[r::Expr]) -> Checked {
    let [point, buckets] = args else {
        return Ok(());
    };
    if !types::supports_ordering(input_argument_type(point)) {
        return Err(format!(
            "First argument to RANGE_BUCKET of type {} does not support ordering",
            point.ty().short_type_name()
        ));
    }
    match buckets.ty() {
        Type::Array(element) if !types::supports_ordering(element) => Err(format!(
            "Second argument to RANGE_BUCKET of type {} is not supported because array \
             element type does not support ordering",
            buckets.ty().short_type_name()
        )),
        Type::Array(_) => Ok(()),
        other => Err(format!(
            "Second argument of RANGE_BUCKET must be an array but was {}",
            other.short_type_name()
        )),
    }
}

fn array_concat(args: &[r::Expr]) -> Checked {
    match args.iter().find(|a| !matches!(a.ty(), Type::Array(_))) {
        None => Ok(()),
        Some(bad) => Err(format!(
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was {}",
            argument_debug_string(bad)
        )),
    }
}

/// BigQuery rejects, before matching a signature, concatenating paths of two graphs or paths
/// whose adjacent node types share no property.
fn path_concatenation(args: &[r::Expr]) -> Checked {
    let mut nodes = Vec::with_capacity(args.len());
    for arg in args {
        let Type::GraphPath(path) = arg.ty() else {
            return Ok(());
        };
        nodes.push(path.node_type());
    }
    for (previous, next) in nodes.iter().zip(&nodes[1..]) {
        let same_graph = previous.graph_reference().len() == next.graph_reference().len()
            && previous
                .graph_reference()
                .iter()
                .zip(next.graph_reference())
                .all(|(a, b)| a.eq_ignore_case(b));
        if !same_graph {
            return Err("Cannot concatenate paths from different graphs".to_owned());
        }
        if !next
            .property_types()
            .iter()
            .any(|property| previous.property_types().contains(property))
        {
            return Err(
                "Cannot concatenate paths where the tail of the first path and the head of the \
                 second path have no shared properties"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

fn array_agg(args: &[r::Expr]) -> Checked {
    match args.first().map(r::Expr::ty) {
        Some(ty @ Type::Array(_)) => Err(format!(
            "The argument to ARRAY_AGG must not be an array type but was {}",
            ty.internal_short_type_name()
        )),
        _ => Ok(()),
    }
}

fn array_is_distinct(args: &[r::Expr]) -> Checked {
    let Some(arg) = args.first().filter(|arg| !types::is_untyped_argument(arg)) else {
        return Ok(());
    };
    match arg.ty() {
        Type::Array(element) if types::supports_grouping(element) => Ok(()),
        Type::Array(_) => Err(format!(
            "ARRAY_IS_DISTINCT cannot be used on argument of type {} because the array's \
             element type does not support grouping",
            arg.ty().short_type_name()
        )),
        _ => Err(format!(
            "ARRAY_IS_DISTINCT cannot be used on non-array type {}",
            argument_user_facing_name(arg)
        )),
    }
}

const RAW_KEY_TYPES: [&str; 2] = ["AES_CBC_PKCS", "AES_GCM"];

const KEYSET_KEY_TYPES: [&str; 2] = ["AEAD_AES_GCM_256", "DETERMINISTIC_AEAD_AES_SIV_CMAC_256"];

fn check_key_type(
    builtin: BuiltinFunction,
    args: &[r::Expr],
    span: Span,
    position: u8,
    supported: [&str; 2],
) -> Result<()> {
    let requirement = match args.get(usize::from(position)) {
        None | Some(r::Expr::Parameter { .. }) => return Ok(()),
        Some(r::Expr::Literal {
            value,
            has_explicit_type: false,
            ..
        }) if !matches!(value, r::Value::Null) => match value {
            r::Value::String(value) if !supported.contains(&value.as_str()) => format!(
                "must be one of '{}', '{}', but is '{value}'",
                supported[0], supported[1]
            ),
            _ => return Ok(()),
        },
        Some(_) => "must be a string literal or query parameter".to_owned(),
    };
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "{} argument (key type) in function {} {requirement}",
            if position == 0 { "First" } else { "Second" },
            builtin.sql_name()
        ),
    ))
}
