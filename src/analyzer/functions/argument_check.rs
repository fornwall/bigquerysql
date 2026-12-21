use crate::analyzer::types;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

use super::matcher::input_argument_type;
use super::message::argument_debug_string;
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgumentCheck {
    Format,
    RawKeyType(usize),
    KeysetKeyType(usize),
    ProductBuiltin,
    Collate,
    Equality(&'static str),
    Ordering(&'static str),
    Grouping(&'static str),
    GreatestLeast,
    ArrayConcat,
    PathConcatenation,
    ArrayAgg,
    ArrayIsDistinct,
    DatePartTrunc,
    DatePartDiff,
    DatePartAddSub,
    DatePartTimeAddSub,
    DatePartLastDay,
    RangeBucket,
    RangeConstructor,
    RangeArgumentsMustBeTyped(&'static [usize]),
    GenerateDateArray,
    GenerateTimestampArray,
    ArrayElementEquality,
    /// At least this many arguments, counted before any signature is matched.
    MinimumArguments(usize),
}

fn date_part_literal(e: &r::Expr) -> Option<crate::types::DateTimestampPart> {
    match e {
        r::Expr::Literal {
            value: r::Value::DatePart(p),
            ..
        } => Some(*p),
        _ => None,
    }
}

fn unsupported_date_part(
    b: BuiltinFunction,
    part: crate::types::DateTimestampPart,
    source: Option<&r::Expr>,
    span: Span,
) -> Error {
    let name = b.sql_name();
    let mut message = format!("{name} does not support the {} date part", part.to_sql());
    if let Some(source) = source {
        let _ = write!(
            message,
            " when the argument is {} type",
            super::message::argument_user_facing_name(source)
        );
    }
    Error::type_mismatch(Some(span), message)
}

impl ArgumentCheck {
    pub(super) fn check(self, b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
        let (label, supported): (&str, fn(&Type) -> bool) = match self {
            ArgumentCheck::Format => return super::format::check(args, span),
            ArgumentCheck::RawKeyType(position) => {
                return check_key_type(b, args, span, position, RAW_KEY_TYPES);
            }
            ArgumentCheck::KeysetKeyType(position) => {
                return check_key_type(b, args, span, position, KEYSET_KEY_TYPES);
            }
            ArgumentCheck::ProductBuiltin => return super::bigquery_builtins::check(b, args, span),
            ArgumentCheck::Collate => {
                if let Some(second) = args.get(1)
                    && !matches!(
                        second,
                        r::Expr::Literal {
                            value: r::Value::String(_),
                            has_explicit_type: false,
                            ..
                        }
                    )
                {
                    return Err(Error::invalid_clause_argument(
                        Some(span),
                        "The second argument of COLLATE() must be a string literal",
                    ));
                }
                return Ok(());
            }
            ArgumentCheck::Equality(label) => (label, types::supports_equality),
            ArgumentCheck::Ordering(label) => (label, types::supports_ordering),
            ArgumentCheck::Grouping(label) => (label, types::supports_grouping),
            ArgumentCheck::GreatestLeast => {
                if let Some(bad) = first_unsupported(args, types::supports_ordering) {
                    return Err(unsupported_argument(&b.sql_name(), bad, span));
                }
                if args.iter().any(|a| matches!(a.ty(), Type::Array(_))) {
                    let name = b.sql_name();
                    return Err(Error::feature_not_enabled(
                        Some(span),
                        format!("{name}() on arrays require the FEATURE_ARRAY_GREATEST_LEAST flag"),
                    ));
                }
                return Ok(());
            }
            ArgumentCheck::ArrayConcat => return array_concat(args, span),
            ArgumentCheck::PathConcatenation => return path_concatenation(args, span),
            ArgumentCheck::ArrayAgg => return array_agg(args, span),
            ArgumentCheck::ArrayIsDistinct => return array_is_distinct(args, span),
            ArgumentCheck::DatePartTrunc => return trunc_date_part(b, args, span),
            ArgumentCheck::DatePartDiff => return diff_date_part(b, args, span),
            ArgumentCheck::DatePartAddSub => return add_sub_date_part(b, args, span),
            ArgumentCheck::DatePartTimeAddSub => {
                return time_add_sub_date_part(b, args, span);
            }
            ArgumentCheck::DatePartLastDay => return last_day_date_part(b, args, span),
            ArgumentCheck::RangeBucket => return range_bucket(args, span),
            ArgumentCheck::RangeConstructor => return range_constructor(args, span),
            ArgumentCheck::RangeArgumentsMustBeTyped(positions) => {
                return range_arguments_must_be_typed(args, positions, span);
            }
            ArgumentCheck::GenerateDateArray => {
                return generate_array_date_part(b, args, span, true);
            }
            ArgumentCheck::GenerateTimestampArray => {
                return generate_array_date_part(b, args, span, false);
            }
            ArgumentCheck::MinimumArguments(minimum) => {
                if args.len() >= minimum {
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
            ArgumentCheck::ArrayElementEquality => {
                for arg in args {
                    if let Type::Array(element) = arg.ty()
                        && !types::supports_equality(element)
                    {
                        let name = b.sql_name();
                        return Err(Error::type_mismatch(
                            Some(span),
                            format!(
                                "{name} cannot be used on argument of type {} because the \
                                 array's element type does not support equality",
                                arg.ty().short_type_name()
                            ),
                        ));
                    }
                }
                return Ok(());
            }
        };
        match first_unsupported(args, supported) {
            Some(bad) => Err(unsupported_argument(label, bad, span)),
            None => Ok(()),
        }
    }
}

fn first_unsupported(args: &[r::Expr], supported: fn(&Type) -> bool) -> Option<&r::Expr> {
    args.iter().find(|a| !supported(input_argument_type(a)))
}

fn unsupported_argument(label: &str, bad: &r::Expr, span: Span) -> Error {
    Error::no_matching_signature(
        Some(span),
        format!(
            "{label} is not defined for arguments of type {}",
            argument_debug_string(bad)
        ),
    )
}

const RANGE_ELEMENT_TYPES: [Type; 3] = [Type::Date, Type::Datetime, Type::Timestamp];

fn range_constructor(args: &[r::Expr], span: Span) -> Result<()> {
    if args.len() != 2 {
        return Err(Error::type_mismatch(
            Some(span),
            "RANGE() must take exactly two arguments",
        ));
    }
    let mut typed = args.iter().filter(|arg| !types::is_untyped_argument(arg));
    let Some(first) = typed.next() else {
        return Err(Error::type_mismatch(
            Some(span),
            "at least one of RANGE() arguments must be typed",
        ));
    };
    for arg in typed {
        let same = arg.ty().equals(first.ty())
            && match struct_type_instance(first, arg) {
                TypeInstance::Same => true,
                TypeInstance::Distinct => false,
                TypeInstance::Untraced => {
                    return Err(Error::unsupported(
                        "whether two RANGE() arguments read one STRUCT type instance",
                    ));
                }
            };
        if !same {
            return Err(Error::type_mismatch(
                Some(span),
                "RANGE() arguments must be of the same type",
            ));
        }
    }
    if types::is_untyped_empty_array(first) || !RANGE_ELEMENT_TYPES.contains(first.ty()) {
        return Err(Error::type_mismatch(
            Some(span),
            format!(
                "{} is not supported by RANGE()",
                super::message::argument_user_facing_name(first)
            ),
        ));
    }
    Ok(())
}

enum TypeInstance {
    Same,
    Distinct,
    Untraced,
}

fn struct_type_instance(a: &r::Expr, b: &r::Expr) -> TypeInstance {
    if !a.ty().nests_fields() || crate::analyzer::aggregate::same_field_path(a, b) {
        TypeInstance::Same
    } else if builds_fresh_type(a) || builds_fresh_type(b) {
        TypeInstance::Distinct
    } else {
        TypeInstance::Untraced
    }
}

fn builds_fresh_type(expr: &r::Expr) -> bool {
    matches!(
        expr,
        r::Expr::Literal { .. } | r::Expr::MakeStruct { .. } | r::Expr::Cast { .. }
    )
}

fn range_arguments_must_be_typed(
    args: &[r::Expr],
    positions: &'static [usize],
    span: Span,
) -> Result<()> {
    if positions.iter().any(|at| *at >= args.len())
        || !positions
            .iter()
            .any(|at| types::is_untyped_null(&args[*at]))
    {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(span),
        "A literal NULL argument cannot be accepted in place of RANGE. Add a CAST to specify \
         the type like CAST(NULL AS RANGE<DATE>). Range supports DATE, DATETIME, and TIMESTAMP",
    ))
}

fn range_bucket(args: &[r::Expr], span: Span) -> Result<()> {
    if args.len() != 2 {
        return Ok(());
    }
    if !types::supports_ordering(input_argument_type(&args[0])) {
        return Err(Error::type_mismatch(
            Some(span),
            format!(
                "First argument to RANGE_BUCKET of type {} does not support ordering",
                args[0].ty().short_type_name()
            ),
        ));
    }
    match args[1].ty() {
        Type::Array(element) if !types::supports_ordering(element) => Err(Error::type_mismatch(
            Some(span),
            format!(
                "Second argument to RANGE_BUCKET of type {} is not supported because array \
                     element type does not support ordering",
                args[1].ty().short_type_name()
            ),
        )),
        Type::Array(_) => Ok(()),
        other => Err(Error::type_mismatch(
            Some(span),
            format!(
                "Second argument of RANGE_BUCKET must be an array but was {}",
                other.short_type_name()
            ),
        )),
    }
}

fn generate_array_date_part(
    b: BuiltinFunction,
    args: &[r::Expr],
    span: Span,
    date: bool,
) -> Result<()> {
    if date && args.len() != 2 && args.len() != 4 {
        let name = b.sql_name();
        return Err(Error::type_mismatch(
            Some(span),
            format!(
                "Expected either {name}(start, end) or {name}(start, end, INTERVAL int \
                 [date_part])"
            ),
        ));
    }
    if args.len() != 4 {
        return Ok(());
    }
    let Some(part) = date_part_literal(&args[3]) else {
        return Ok(());
    };
    use crate::types::DateTimestampPart as P;
    let supported = if date {
        matches!(part, P::Year | P::Quarter | P::Month | P::Week | P::Day)
    } else {
        matches!(
            part,
            P::Microsecond | P::Millisecond | P::Second | P::Minute | P::Hour | P::Day
        )
    };
    if supported {
        Ok(())
    } else {
        Err(unsupported_date_part(b, part, None, span))
    }
}

fn array_concat(args: &[r::Expr], span: Span) -> Result<()> {
    let Some(bad) = args.iter().find(|a| !matches!(a.ty(), Type::Array(_))) else {
        return Ok(());
    };
    Err(Error::type_mismatch(
        Some(span),
        format!(
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was {}",
            argument_debug_string(bad)
        ),
    ))
}

/// BigQuery rejects, before matching a signature, concatenating paths of two graphs or paths
/// whose adjacent node types share no property.
fn path_concatenation(args: &[r::Expr], span: Span) -> Result<()> {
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
        let message = if !same_graph {
            "Cannot concatenate paths from different graphs"
        } else if !next
            .property_types()
            .iter()
            .any(|property| previous.property_types().contains(property))
        {
            "Cannot concatenate paths where the tail of the first path and the head of the second \
             path have no shared properties"
        } else {
            continue;
        };
        return Err(Error::type_mismatch(Some(span), message));
    }
    Ok(())
}

fn array_agg(args: &[r::Expr], span: Span) -> Result<()> {
    let Some(arg) = args.first() else {
        return Ok(());
    };
    if !matches!(arg.ty(), Type::Array(_)) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(span),
        format!(
            "The argument to ARRAY_AGG must not be an array type but was {}",
            arg.ty().internal_short_type_name()
        ),
    ))
}

fn array_is_distinct(args: &[r::Expr], span: Span) -> Result<()> {
    let Some(arg) = args.first() else {
        return Ok(());
    };
    if types::is_untyped_argument(arg) {
        return Ok(());
    }
    let Type::Array(element) = arg.ty() else {
        return Err(Error::type_mismatch(
            Some(span),
            format!(
                "ARRAY_IS_DISTINCT cannot be used on non-array type {}",
                super::message::argument_user_facing_name(arg)
            ),
        ));
    };
    if types::supports_grouping(element) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(span),
        format!(
            "ARRAY_IS_DISTINCT cannot be used on argument of type {} because the array's \
             element type does not support grouping",
            arg.ty().short_type_name()
        ),
    ))
}

fn date_part_check(
    b: BuiltinFunction,
    args: &[r::Expr],
    span: Span,
    part_at: usize,
    exact_arity: Option<usize>,
    names_source_type: bool,
    accepts: impl Fn(crate::types::DateTimestampPart, &r::Expr) -> bool,
) -> Result<()> {
    if args.len() <= part_at || exact_arity.is_some_and(|arity| args.len() != arity) {
        return Ok(());
    }
    let Some(part) = date_part_literal(&args[part_at]) else {
        return Ok(());
    };
    if accepts(part, &args[0]) {
        return Ok(());
    }
    Err(unsupported_date_part(
        b,
        part,
        names_source_type.then(|| &args[0]),
        span,
    ))
}

fn trunc_date_part(b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
    use crate::types::DateTimestampPart as P;
    date_part_check(b, args, span, 1, None, false, |part, source| {
        let source = input_argument_type(source);
        match part {
            P::Year
            | P::IsoYear
            | P::Quarter
            | P::Month
            | P::Week
            | P::IsoWeek
            | P::WeekMonday
            | P::WeekTuesday
            | P::WeekWednesday
            | P::WeekThursday
            | P::WeekFriday
            | P::WeekSaturday
            | P::Day => *source != Type::Time,
            P::Hour | P::Minute | P::Second | P::Millisecond | P::Microsecond => {
                *source != Type::Date
            }
            P::Nanosecond | P::Picosecond => false,
            _ => false,
        }
    })
}

fn diff_date_part(b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
    use crate::types::DateTimestampPart as P;
    date_part_check(b, args, span, 2, Some(3), true, |part, source| {
        let source = input_argument_type(source);
        match part {
            P::Year
            | P::IsoYear
            | P::Quarter
            | P::Month
            | P::Week
            | P::WeekMonday
            | P::WeekTuesday
            | P::WeekWednesday
            | P::WeekThursday
            | P::WeekFriday
            | P::WeekSaturday
            | P::IsoWeek => *source != Type::Timestamp && *source != Type::Time,
            P::Day => *source != Type::Time,
            P::Hour | P::Minute | P::Second | P::Millisecond | P::Microsecond => {
                *source != Type::Date
            }
            P::Nanosecond | P::Picosecond => false,
            _ => false,
        }
    })
}

fn add_sub_date_part(b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
    use crate::types::DateTimestampPart as P;
    date_part_check(b, args, span, 2, Some(3), true, |part, source| {
        let source = input_argument_type(source);
        match part {
            P::Year | P::Quarter | P::Month | P::Week => *source != Type::Timestamp,
            P::Day => true,
            P::Hour | P::Minute | P::Second | P::Millisecond | P::Microsecond => {
                *source != Type::Date
            }
            P::Nanosecond | P::Picosecond => false,
            _ => false,
        }
    })
}

fn time_add_sub_date_part(b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
    use crate::types::DateTimestampPart as P;
    date_part_check(b, args, span, 2, Some(3), false, |part, _| {
        matches!(
            part,
            P::Hour | P::Minute | P::Second | P::Millisecond | P::Microsecond
        )
    })
}

fn last_day_date_part(b: BuiltinFunction, args: &[r::Expr], span: Span) -> Result<()> {
    use crate::types::DateTimestampPart as P;
    date_part_check(b, args, span, 1, None, false, |part, _| {
        matches!(
            part,
            P::Year
                | P::IsoYear
                | P::Quarter
                | P::Month
                | P::Week
                | P::IsoWeek
                | P::WeekMonday
                | P::WeekTuesday
                | P::WeekWednesday
                | P::WeekThursday
                | P::WeekFriday
                | P::WeekSaturday
        )
    })
}

const RAW_KEY_TYPES: [&str; 2] = ["AES_CBC_PKCS", "AES_GCM"];

const KEYSET_KEY_TYPES: [&str; 2] = ["AEAD_AES_GCM_256", "DETERMINISTIC_AEAD_AES_SIV_CMAC_256"];

fn check_key_type(
    builtin: BuiltinFunction,
    args: &[r::Expr],
    span: Span,
    position: usize,
    supported: [&str; 2],
) -> Result<()> {
    let Some(argument) = args.get(position) else {
        return Ok(());
    };
    let prefix = || {
        let ordinal = if position == 0 { "First" } else { "Second" };
        format!(
            "{ordinal} argument (key type) in function {}",
            builtin.sql_name()
        )
    };
    let value = match argument {
        r::Expr::Parameter { .. } => return Ok(()),
        r::Expr::Literal {
            value: r::Value::String(value),
            has_explicit_type: false,
            ..
        } => value,
        r::Expr::Literal {
            value,
            has_explicit_type: false,
            ..
        } if !matches!(value, r::Value::Null) => return Ok(()),
        _ => {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!("{} must be a string literal or query parameter", prefix()),
            ));
        }
    };
    if supported.contains(&value.as_str()) {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "{} must be one of '{}', '{}', but is '{value}'",
            prefix(),
            supported[0],
            supported[1]
        ),
    ))
}
