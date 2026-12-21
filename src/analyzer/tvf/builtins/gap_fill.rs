use super::BuiltinCall;
use super::range::column_index;
use crate::analyzer::{Analyzer, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::encoding::interval;
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::{StructField, Type};

const TIME_COLUMN: usize = 1;
const BUCKET_WIDTH: usize = 2;
const PARTITIONING_COLUMNS: usize = 3;
const VALUE_COLUMNS: usize = 4;
const ORIGIN: usize = 5;
const IGNORE_NULL_VALUES: usize = 6;

pub(super) fn signature() -> TableValuedFunctionSignature {
    let field = StructField {
        name: None,
        ty: Type::String,
    };
    let methods = Type::Array(Type::Struct(vec![field.clone(), field].into()).into());
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::any_relation().with_name("table"),
            Argument::scalar("ts_column", Type::String),
            Argument::scalar("bucket_width", Type::Interval),
            Argument::scalar("partitioning_columns", Type::Array(Type::String.into()))
                .optional(Some(r::Value::Array(Vec::new()))),
            Argument::scalar("value_columns", methods).optional(Some(r::Value::Array(Vec::new()))),
            Argument::any_scalar()
                .with_name("origin")
                .optional(Some(r::Value::Null)),
            Argument::scalar("ignore_null_values", Type::Bool).optional(Some(r::Value::Bool(true))),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn resolve(
    analyzer: &mut Analyzer<'_>,
    call: &BuiltinCall<'_>,
) -> Result<Vec<Column>, String> {
    for index in 1..call.bound.arguments.len() {
        let number = index + 1;
        match call.literal(index) {
            None if index != BUCKET_WIDTH => {
                return Err(format!("Argument {number} must a literal"));
            }
            Some(r::Value::Null)
                if matches!(index, TIME_COLUMN | BUCKET_WIDTH | IGNORE_NULL_VALUES) =>
            {
                return Err(format!("Argument {number} must be non-NULL"));
            }
            _ => {}
        }
    }
    let (_, input) = call.input();
    let time_name = call
        .string(TIME_COLUMN)
        .expect("the signature requires a string");
    let time_index = column_index(input, time_name)?;
    let time_type = input[time_index].ty();
    if !matches!(time_type, Type::Timestamp | Type::Datetime | Type::Date) {
        return Err(format!(
            "Column {time_name} is not of TIMESTAMP, DATE or DATETIME type"
        ));
    }
    if let Some(origin) = call.expr(ORIGIN)
        && !origin.is_null_literal()
        && origin.ty() != time_type
    {
        return Err(format!(
            "Type of origin argument ({}) doesn't match time column type ({})",
            origin.ty().short_type_name(),
            time_type.short_type_name()
        ));
    }

    let partitions = array(call, PARTITIONING_COLUMNS)
        .iter()
        .map(|value| match value {
            r::Value::String(name) => Ok(name.as_str()),
            _ => Err("Unexpected NULL element".to_string()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    check_duplicates(&partitions, "partitioning")?;
    let mut output = vec![input[time_index].clone()];
    let mut used = vec![time_index];
    let mut partition_error = None;
    for name in partitions {
        let index = column_index(input, name)?;
        let ty = input[index].ty();
        if let Some(description) = types::unpartitionable_description(ty) {
            return Err(format!(
                "Column {name} ({description}) is not allowed for partitioning"
            ));
        }
        if matches!(ty, Type::Array(_) | Type::Struct(_)) {
            partition_error.get_or_insert_with(|| {
                format!(
                    "Column {name} ({}) is not allowed for partitioning",
                    ty.external_name()
                )
            });
        }
        add_column(input, index, name, &mut used, &mut output)?;
    }
    let values = array(call, VALUE_COLUMNS)
        .iter()
        .map(value_method)
        .collect::<Result<Vec<_>, _>>()?;
    let names: Vec<_> = values.iter().map(|(name, _)| *name).collect();
    check_duplicates(&names, "value")?;
    for (name, method) in values {
        let index = column_index(input, name)?;
        let ty = input[index].ty();
        if method.eq_ignore_case("linear") && !ty.is_numeric() {
            return Err(format!(
                "Column {name} ({}) is not allowed for linear interpolation. Only columns with \
                 numeric types are allowed",
                ty.external_name()
            ));
        }
        add_column(input, index, name, &mut used, &mut output)?;
    }
    let width_error = match call.expr(BUCKET_WIDTH).and_then(interval_literal) {
        Some(width) => invalid_width(time_type, width).map(Into::into),
        None => Some("Argument 3 must be a valid INTERVAL literal".into()),
    };
    if let Some(reason) = width_error.or(partition_error) {
        analyzer
            .deferred_errors
            .defer(ErrorPriority::BuiltinTvf, reason);
    }
    Ok(output)
}

fn array<'a>(call: &BuiltinCall<'a>, index: usize) -> &'a [r::Value] {
    match call.literal(index) {
        Some(r::Value::Array(values)) => values,
        Some(r::Value::Null) => &[],
        _ => unreachable!("the signature requires an array"),
    }
}

fn value_method(value: &r::Value) -> Result<(&str, &str), String> {
    let r::Value::Struct(fields) = value else {
        return Err("Unexpected NULL element".into());
    };
    let r::Value::String(name) = &fields[0] else {
        return Err("Unexpected NULL column name".into());
    };
    let r::Value::String(method) = &fields[1] else {
        return Err("Unexpected NULL gap filling method".into());
    };
    if !["null", "locf", "linear"]
        .iter()
        .any(|allowed| method.eq_ignore_case(allowed))
    {
        return Err(format!("Unsupported gap filling method '{method}'"));
    }
    Ok((name, method))
}

fn check_duplicates(names: &[&str], kind: &str) -> Result<(), String> {
    let mut seen = NameSet::default();
    match names.iter().find(|name| !seen.insert(name)) {
        Some(name) => Err(format!("Duplicate column {name} in {kind} columns")),
        None => Ok(()),
    }
}

fn add_column(
    input: &[Column],
    index: usize,
    name: &str,
    used: &mut Vec<usize>,
    output: &mut Vec<Column>,
) -> Result<(), String> {
    if used.contains(&index) {
        return Err(format!(
            "Column {name} can only be used once, either as a time, partitioning, or value column"
        ));
    }
    used.push(index);
    output.push(input[index].clone());
    Ok(())
}

pub(super) fn interval_literal(expr: &r::Expr) -> Option<interval::Interval> {
    match expr {
        r::Expr::Literal {
            value:
                r::Value::Interval {
                    months,
                    days,
                    nanos,
                },
            ..
        } => Some(interval::Interval {
            months: *months,
            days: *days,
            nanos: *nanos,
        }),
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::InternalInterval),
            args,
            ..
        } => {
            let [
                r::Expr::Literal {
                    value: r::Value::Int64(value),
                    ..
                },
                r::Expr::Literal {
                    value: r::Value::DatePart(part),
                    ..
                },
            ] = args.as_slice()
            else {
                return None;
            };
            interval::from_integer(*value, *part).ok()
        }
        _ => None,
    }
}

fn invalid_width(ty: &Type, width: interval::Interval) -> Option<&'static str> {
    let interval::Interval {
        months,
        days,
        nanos,
    } = width;
    if *ty == Type::Date {
        if nanos > 0 || nanos % 1000 != 0 {
            return Some("Only MONTH and DAY parts are allowed in bucket width INTERVAL");
        }
        if months < 0 || days < 0 {
            return Some("Negative bucket width INTERVAL is not allowed");
        }
        return ((months > 0) == (days > 0))
            .then_some("Exactly one non-zero INTERVAL part in bucket width is required");
    }
    if nanos % 1000 != 0 {
        return Some("Bucket width INTERVAL with nanoseconds precision is not allowed");
    }
    if *ty == Type::Timestamp {
        if months != 0 {
            return Some("Bucket width INTERVAL with non-zero MONTH part is not allowed");
        }
        if days < 0 || nanos < 0 {
            return Some("Negative bucket width INTERVAL is not allowed");
        }
        if days != 0 && nanos != 0 {
            return Some("Bucket width INTERVAL with mixed DAY and subsecond parts is not allowed");
        }
        return (days == 0 && nanos == 0).then_some("Zero bucket width INTERVAL is not allowed");
    }
    if months < 0 || days < 0 || nanos < 0 {
        return Some("Negative bucket width INTERVAL is not allowed");
    }
    let parts = usize::from(months != 0) + usize::from(days != 0) + usize::from(nanos != 0);
    (parts != 1).then_some("Exactly one non-zero INTERVAL part in bucket width is required")
}
