use super::matcher::input_argument_type;
use super::*;
use crate::ascii::same_names;
use crate::types::DateTimestampPart;

/// A call of a builtin, for the checks and the computed result types that the registry names.
pub(super) struct Arguments<'a> {
    pub(super) function: BuiltinFunction,
    pub(super) args: &'a [r::Expr],
    /// The signature that they match, once they are coerced to it.
    pub(super) matched: Option<&'a Matched>,
    pub(super) span: Span,
}

/// Rejects arguments that the signatures of a function would take.
pub(super) type ArgumentCheck = fn(&Arguments<'_>) -> Result<()>;

impl Arguments<'_> {
    pub(super) fn named(&self, name: &str) -> Option<&r::Expr> {
        self.matched?.named(self.args, name)
    }

    fn type_mismatch(&self, message: impl std::fmt::Display) -> Result<()> {
        Err(mismatch!(self.span, "{message}"))
    }

    pub(super) fn require(&self, holds: bool, message: impl std::fmt::Display) -> Result<()> {
        if holds {
            return Ok(());
        }
        Err(invalid!(self.span, "{message}"))
    }
}

/// The value of `expr` if it is a literal, perhaps in casts.
pub(super) fn literal(expr: &r::Expr) -> Option<&r::Value> {
    remove_wrapping_casts(expr).as_literal()
}

/// The text of `expr` if it is a string literal, perhaps in casts.
pub(super) fn string(expr: &r::Expr) -> Option<&str> {
    literal(expr)?.as_string()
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
        let weekday = matches!(
            part,
            P::WeekMonday
                | P::WeekTuesday
                | P::WeekWednesday
                | P::WeekThursday
                | P::WeekFriday
                | P::WeekSaturday
        );
        let calendar = whole || weekday || matches!(part, P::IsoYear | P::IsoWeek);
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
}

pub(super) fn date_part(call: &Arguments<'_>, part_use: DatePartUse) -> Result<()> {
    use DatePartUse as Use;

    let args = call.args;
    let (part, arity) = match part_use {
        Use::Truncate | Use::LastDay => (args.get(1), None),
        Use::Difference | Use::Shift | Use::ShiftTime => (args.get(2), Some(3)),
        Use::GenerateDates | Use::GenerateTimestamps => (args.get(3), Some(4)),
    };
    let name = call.function.sql_name();
    if part_use == Use::GenerateDates && !matches!(args.len(), 2 | 4) {
        return call.type_mismatch(format!(
            "Expected either {name}(start, end) or {name}(start, end, INTERVAL int [date_part])"
        ));
    }
    let Some(r::Value::DatePart(part)) = part.and_then(r::Expr::as_literal) else {
        return Ok(());
    };
    if arity.is_some_and(|arity| args.len() != arity)
        || part_use.supports(*part, input_argument_type(&args[0]))
    {
        return Ok(());
    }
    let mut message = format!("{name} does not support the {} date part", part.to_sql());
    if matches!(part_use, Use::Difference | Use::Shift) {
        let ty = argument_user_facing_name(&args[0]);
        message += &format!(" when the argument is {ty} type");
    }
    call.type_mismatch(message)
}

pub(super) fn collate(call: &Arguments<'_>) -> Result<()> {
    let name = call.args.get(1).map(types::literal_value);
    call.require(
        matches!(name, None | Some(Some(r::Value::String(_)))),
        "The second argument of COLLATE() must be a string literal",
    )
}

pub(super) fn minimum_arguments(call: &Arguments<'_>, minimum: usize) -> Result<()> {
    let name = call.function.sql_name();
    call.require(
        call.args.len() >= minimum,
        format_args!("Function {name}() requires at least {minimum} arguments"),
    )
}

pub(super) fn equality(call: &Arguments<'_>) -> Result<()> {
    comparable(call, types::supports_equality)
}

pub(super) fn grouping(call: &Arguments<'_>) -> Result<()> {
    comparable(call, types::supports_grouping)
}

pub(super) fn ordering(call: &Arguments<'_>) -> Result<()> {
    comparable(call, types::supports_ordering)
}

pub(super) fn bitwise(call: &Arguments<'_>) -> Result<()> {
    let types = [call.args[0].ty(), call.args[1].ty()];
    if matches!(
        types,
        [Type::Int64, Type::Int64] | [Type::Bytes, Type::Bytes]
    ) {
        return Ok(());
    }
    let (operator, [left, right]) = (call.function.sql_name(), types.map(Type::debug_string));
    call.type_mismatch(format_args!(
        "Bitwise operator {operator} requires two integer/BYTES arguments of the same type, but \
         saw {left} and {right}"
    ))
}

pub(super) fn shift(call: &Arguments<'_>) -> Result<()> {
    let ty = call.args[0].ty();
    if matches!(ty, Type::Int64 | Type::Bytes) {
        return Ok(());
    }
    let (operator, ty) = (call.function.sql_name(), ty.debug_string());
    call.type_mismatch(format_args!(
        "The first argument to bitwise operator {operator} must be an integer or BYTES but saw {ty}"
    ))
}

fn comparable(call: &Arguments<'_>, is_supported: fn(&Type) -> bool) -> Result<()> {
    use BuiltinFunction as F;
    let mut args = call.args.iter();
    let Some(bad) = args.find(|arg| !is_supported(input_argument_type(arg))) else {
        return Ok(());
    };
    let comparison = match call.function {
        F::InternalEqual => "Equality",
        F::InternalNotEqual => "Inequality",
        F::InternalLess | F::InternalLessOrEqual => "Less than",
        F::InternalGreater | F::InternalGreaterOrEqual => "Greater than",
        F::Grouping | F::InternalIsDistinctFrom | F::InternalIsNotDistinctFrom => "Grouping",
        other => &other.sql().signature_sql_name(other.name()),
    };
    let ty = argument_debug_string(bad);
    reject!(
        call.span,
        "{comparison} is not defined for arguments of type {ty}"
    )
}

pub(super) fn array_element_equality(call: &Arguments<'_>) -> Result<()> {
    for arg in call.args {
        let ty = arg.ty();
        if let Type::Array(element) = ty
            && !types::supports_equality(element)
        {
            let name = call.function.sql_name();
            return call.type_mismatch(format_args!(
                "{name} cannot be used on argument of type {ty:#} because the array's element \
                 type does not support equality"
            ));
        }
    }
    Ok(())
}

/// The second argument is a literal pattern, which decides the type of the result.
pub(super) fn regexp_groups(call: &Arguments<'_>) -> Result<()> {
    let [_, pattern] = call.args else {
        return Ok(());
    };
    let required = match input_argument_type(pattern) {
        Type::String | Type::Bytes if is_literal(pattern) => return Ok(()),
        Type::String | Type::Bytes => "literal",
        _ => "STRING or BYTES",
    };
    call.type_mismatch(format!(
        "The regexp argument of REGEXP_EXTRACT_GROUPS must be a {required}"
    ))
}

/// Whether two types are the same one: each `STRUCT` expression makes a type of its own.
fn is_one_type(left: &Type, right: &Type) -> bool {
    match (left, right) {
        (Type::Struct(left), Type::Struct(right)) => Arc::ptr_eq(left, right),
        (Type::Array(left), Type::Array(right)) => is_one_type(left, right),
        _ => left == right,
    }
}

pub(super) fn range_constructor(call: &Arguments<'_>) -> Result<()> {
    if call.args.len() != 2 {
        return call.type_mismatch("RANGE() must take exactly two arguments");
    }
    let mut typed = (call.args.iter()).filter(|arg| !types::is_untyped_null_argument(arg));
    let Some(first) = typed.next() else {
        return call.type_mismatch("at least one of RANGE() arguments must be typed");
    };
    if !typed.all(|arg| is_one_type(arg.ty(), first.ty())) {
        return call.type_mismatch("RANGE() arguments must be of the same type");
    }
    if !matches!(first.ty(), Type::Date | Type::Datetime | Type::Timestamp) {
        let ty = argument_user_facing_name(first);
        return call.type_mismatch(format_args!("{ty} is not supported by RANGE()"));
    }
    Ok(())
}

/// The first `ranges` arguments are ranges, none of them an untyped `NULL`.
pub(super) fn typed_ranges(call: &Arguments<'_>, ranges: usize) -> Result<()> {
    let ranges = call.args.get(..ranges).unwrap_or_default();
    if ranges.iter().any(types::is_untyped_null_argument) {
        return call.type_mismatch(
            "A literal NULL argument cannot be accepted in place of RANGE. Add a CAST to specify \
             the type like CAST(NULL AS RANGE<DATE>). Range supports DATE, DATETIME, and TIMESTAMP",
        );
    }
    Ok(())
}

pub(super) fn range_bucket(call: &Arguments<'_>) -> Result<()> {
    let [point, buckets] = call.args else {
        return Ok(());
    };
    if !types::supports_ordering(input_argument_type(point)) {
        let ty = point.ty();
        return call.type_mismatch(format_args!(
            "First argument to RANGE_BUCKET of type {ty:#} does not support ordering"
        ));
    }
    match buckets.ty() {
        Type::Array(element) if types::supports_ordering(element) => Ok(()),
        ty @ Type::Array(_) => call.type_mismatch(format_args!(
            "Second argument to RANGE_BUCKET of type {ty:#} is not supported because array element \
             type does not support ordering"
        )),
        other => call.type_mismatch(format_args!(
            "Second argument of RANGE_BUCKET must be an array but was {other:#}"
        )),
    }
}

pub(super) fn array_concat(call: &Arguments<'_>) -> Result<()> {
    let mut args = call.args.iter();
    let Some(bad) = args.find(|arg| !matches!(arg.ty(), Type::Array(_))) else {
        return Ok(());
    };
    let ty = argument_debug_string(bad);
    call.type_mismatch(format_args!(
        "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was {ty}"
    ))
}

/// BigQuery rejects unrelated paths before matching a signature.
pub(super) fn path_concatenation(call: &Arguments<'_>) -> Result<()> {
    let mut nodes = Vec::with_capacity(call.args.len());
    for arg in call.args {
        let Type::GraphPath(path) = arg.ty() else {
            return Ok(());
        };
        nodes.push(&path.node_type);
    }
    for (previous, next) in nodes.iter().zip(&nodes[1..]) {
        if !same_names(&previous.graph_reference, &next.graph_reference) {
            return call.type_mismatch("Cannot concatenate paths from different graphs");
        }
        let mut properties = next.property_types.iter();
        if !properties.any(|property| previous.property_types.contains(property)) {
            return call.type_mismatch(
                "Cannot concatenate paths where the tail of the first path and the head of the \
                 second path have no shared properties",
            );
        }
    }
    Ok(())
}

pub(super) fn array_agg(call: &Arguments<'_>) -> Result<()> {
    let Some(array) = call
        .args
        .first()
        .filter(|arg| matches!(arg.ty(), Type::Array(_)))
    else {
        return Ok(());
    };
    let ty = argument_debug_string(array);
    call.type_mismatch(format_args!(
        "The argument to ARRAY_AGG must not be an array type but was {ty}"
    ))
}

pub(super) fn array_is_distinct(call: &Arguments<'_>) -> Result<()> {
    let arg = call.args.first();
    let Some(arg) = arg.filter(|arg| !types::is_untyped_null_argument(arg)) else {
        return Ok(());
    };
    match arg.ty() {
        Type::Array(element) if types::supports_grouping(element) => Ok(()),
        ty @ Type::Array(_) => call.type_mismatch(format_args!(
            "ARRAY_IS_DISTINCT cannot be used on argument of type {ty:#} because the array's \
             element type does not support grouping"
        )),
        _ => {
            let ty = argument_user_facing_name(arg);
            call.type_mismatch(format_args!(
                "ARRAY_IS_DISTINCT cannot be used on non-array type {ty}"
            ))
        }
    }
}

/// The argument at `position` is a type of key, one of `supported`.
pub(super) fn key_type(call: &Arguments<'_>, position: usize, supported: &[&str]) -> Result<()> {
    let requirement = match call.args.get(position) {
        None | Some(r::Expr::Parameter { .. }) => return Ok(()),
        Some(r::Expr::Literal {
            value,
            has_explicit_type: false,
            ..
        }) if !matches!(value, r::Value::Null) => match value {
            r::Value::String(value) if !supported.contains(&value.as_str()) => format!(
                "must be one of '{}', but is '{value}'",
                supported.join("', '")
            ),
            r::Value::String(value)
                if value != FPE_KEY_TYPE
                    && supported.contains(&FPE_KEY_TYPE)
                    && call.args.len() > position + 1 =>
            {
                reject!(
                    call.span,
                    "Metadata argument is not supported for key type '{value}'"
                );
            }
            _ => return Ok(()),
        },
        Some(_) => "must be a string literal or query parameter".to_owned(),
    };
    let place = if position == 0 { "First" } else { "Second" };
    let name = call.function.sql_name();
    reject!(
        call.span,
        "{place} argument (key type) in function {name} {requirement}"
    )
}
