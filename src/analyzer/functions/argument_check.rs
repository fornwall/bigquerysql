use std::sync::Arc;

use crate::analyzer::types;
use crate::ascii::same_names;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{DateTimestampPart, Type};

use super::builtins::FPE_KEY_TYPE;
use super::constraint::remove_wrapping_casts;
use super::matcher::{Matched, input_argument_type};
use super::message::{argument_debug_string, argument_user_facing_name};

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
    /// The argument of the parameter called `name`.
    pub(super) fn named(&self, name: &str) -> Option<&r::Expr> {
        self.matched?.named(self.args, name)
    }

    fn type_mismatch(&self, message: impl Into<String>) -> Result<()> {
        Err(Error::type_mismatch(self.span, message))
    }
}

/// The value of `expr` if it is a literal, perhaps in casts.
pub(super) fn literal(expr: &r::Expr) -> Option<&r::Value> {
    remove_wrapping_casts(expr).as_literal()
}

/// The text of `expr` if it is a string literal, perhaps in casts.
pub(super) fn string(expr: &r::Expr) -> Option<&str> {
    match literal(expr) {
        Some(r::Value::String(value)) => Some(value),
        _ => None,
    }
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
    let Some(r::Expr::Literal {
        value: r::Value::DatePart(part),
        ..
    }) = part
    else {
        return Ok(());
    };
    if arity.is_some_and(|arity| args.len() != arity)
        || part_use.supports(*part, input_argument_type(&args[0]))
    {
        return Ok(());
    }
    let mut message = format!("{name} does not support the {} date part", part.to_sql());
    if matches!(part_use, Use::Difference | Use::Shift) {
        message.push_str(" when the argument is ");
        message.push_str(&argument_user_facing_name(&args[0]));
        message.push_str(" type");
    }
    call.type_mismatch(message)
}

pub(super) fn collate(call: &Arguments<'_>) -> Result<()> {
    match call.args.get(1) {
        None
        | Some(r::Expr::Literal {
            value: r::Value::String(_),
            has_explicit_type: false,
            ..
        }) => Ok(()),
        Some(_) => Err(invalid!(
            call.span,
            "The second argument of COLLATE() must be a string literal"
        )),
    }
}

/// Counts the arguments before any signature is matched.
pub(super) fn minimum_arguments(call: &Arguments<'_>, minimum: usize) -> Result<()> {
    if call.args.len() < minimum {
        reject!(
            call.span,
            "Function {}() requires at least {minimum} arguments",
            call.function.sql_name()
        );
    }
    Ok(())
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

/// The operands of `&`, `|` and `^`.
pub(super) fn bitwise(call: &Arguments<'_>) -> Result<()> {
    match (call.args[0].ty(), call.args[1].ty()) {
        (Type::Int64, Type::Int64) | (Type::Bytes, Type::Bytes) => Ok(()),
        (left, right) => call.type_mismatch(format!(
            "Bitwise operator {} requires two integer/BYTES arguments of the same type, but saw \
             {} and {}",
            call.function.sql_name(),
            left.debug_string(),
            right.debug_string()
        )),
    }
}

/// The first operand of `<<` and `>>`.
pub(super) fn shift(call: &Arguments<'_>) -> Result<()> {
    match call.args[0].ty() {
        Type::Int64 | Type::Bytes => Ok(()),
        other => call.type_mismatch(format!(
            "The first argument to bitwise operator {} must be an integer or BYTES but saw {}",
            call.function.sql_name(),
            other.debug_string()
        )),
    }
}

fn comparable(call: &Arguments<'_>, is_supported: fn(&Type) -> bool) -> Result<()> {
    let mut args = call.args.iter();
    match args.find(|arg| !is_supported(input_argument_type(arg))) {
        Some(bad) => Err(invalid!(
            call.span,
            "{} is not defined for arguments of type {}",
            comparison_name(call.function),
            argument_debug_string(bad)
        )),
        None => Ok(()),
    }
}

pub(super) fn greatest_least(call: &Arguments<'_>) -> Result<()> {
    ordering(call)?;
    if (call.args.iter()).any(|arg| matches!(arg.ty(), Type::Array(_))) {
        reject!(
            call.span,
            "{}() on arrays require the FEATURE_ARRAY_GREATEST_LEAST flag",
            call.function.sql_name()
        );
    }
    Ok(())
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

pub(super) fn array_element_equality(call: &Arguments<'_>) -> Result<()> {
    for arg in call.args {
        if let Type::Array(element) = arg.ty()
            && !types::supports_equality(element)
        {
            return call.type_mismatch(format!(
                "{} cannot be used on argument of type {} because the array's element type does \
                 not support equality",
                call.function.sql_name(),
                arg.ty().short_type_name()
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
    let required = match pattern {
        _ if !matches!(input_argument_type(pattern), Type::String | Type::Bytes) => {
            "STRING or BYTES"
        }
        r::Expr::Literal {
            has_explicit_type: false,
            ..
        } => return Ok(()),
        _ => "literal",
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
    if types::is_untyped_empty_array(first)
        || !matches!(first.ty(), Type::Date | Type::Datetime | Type::Timestamp)
    {
        return call.type_mismatch(format!(
            "{} is not supported by RANGE()",
            argument_user_facing_name(first)
        ));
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
        return call.type_mismatch(format!(
            "First argument to RANGE_BUCKET of type {} does not support ordering",
            point.ty().short_type_name()
        ));
    }
    match buckets.ty() {
        Type::Array(element) if !types::supports_ordering(element) => call.type_mismatch(format!(
            "Second argument to RANGE_BUCKET of type {} is not supported because array element \
             type does not support ordering",
            buckets.ty().short_type_name()
        )),
        Type::Array(_) => Ok(()),
        other => call.type_mismatch(format!(
            "Second argument of RANGE_BUCKET must be an array but was {}",
            other.short_type_name()
        )),
    }
}

pub(super) fn array_concat(call: &Arguments<'_>) -> Result<()> {
    match (call.args.iter()).find(|arg| !matches!(arg.ty(), Type::Array(_))) {
        None => Ok(()),
        Some(bad) => call.type_mismatch(format!(
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was {}",
            argument_debug_string(bad)
        )),
    }
}

/// BigQuery rejects, before matching a signature, concatenating paths of two graphs or paths
/// whose adjacent node types share no property.
pub(super) fn path_concatenation(call: &Arguments<'_>) -> Result<()> {
    let mut nodes = Vec::with_capacity(call.args.len());
    for arg in call.args {
        let Type::GraphPath(path) = arg.ty() else {
            return Ok(());
        };
        nodes.push(&path.node_type);
    }
    for (previous, next) in nodes.iter().zip(&nodes[1..]) {
        let same_graph = same_names(&previous.graph_reference, &next.graph_reference);
        if !same_graph {
            return call.type_mismatch("Cannot concatenate paths from different graphs");
        }
        if !next
            .property_types
            .iter()
            .any(|property| previous.property_types.contains(property))
        {
            return call.type_mismatch(
                "Cannot concatenate paths where the tail of the first path and the head of the \
                 second path have no shared properties",
            );
        }
    }
    Ok(())
}

pub(super) fn array_agg(call: &Arguments<'_>) -> Result<()> {
    match call.args.first() {
        Some(arg) if matches!(arg.ty(), Type::Array(_)) => call.type_mismatch(format!(
            "The argument to ARRAY_AGG must not be an array type but was {}",
            argument_debug_string(arg)
        )),
        _ => Ok(()),
    }
}

pub(super) fn array_is_distinct(call: &Arguments<'_>) -> Result<()> {
    let Some(arg) = call
        .args
        .first()
        .filter(|arg| !types::is_untyped_null_argument(arg))
    else {
        return Ok(());
    };
    match arg.ty() {
        Type::Array(element) if types::supports_grouping(element) => Ok(()),
        Type::Array(_) => call.type_mismatch(format!(
            "ARRAY_IS_DISTINCT cannot be used on argument of type {} because the array's element \
             type does not support grouping",
            arg.ty().short_type_name()
        )),
        _ => call.type_mismatch(format!(
            "ARRAY_IS_DISTINCT cannot be used on non-array type {}",
            argument_user_facing_name(arg)
        )),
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
    Err(invalid!(
        call.span,
        "{} argument (key type) in function {} {requirement}",
        if position == 0 { "First" } else { "Second" },
        call.function.sql_name()
    ))
}
