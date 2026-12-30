use super::Arguments;
use super::range::column_index;
use crate::analyzer::types;
use crate::ascii::NameSet;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
};
use crate::encoding::interval;
use crate::error::Result;
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::{StructField, Type};

const TIME_COLUMN: usize = 1;
const BUCKET_WIDTH: usize = 2;
const PARTITIONING_COLUMNS: usize = 3;
const VALUE_COLUMNS: usize = 4;
const ORIGIN: usize = 5;
const IGNORE_NULL_VALUES: usize = 6;

pub(super) fn declared() -> Vec<Argument> {
    let field = StructField {
        name: None,
        ty: Type::String,
    };
    let methods = Type::Array(Type::Struct(vec![field.clone(), field].into()).into());
    vec![
        Argument::new(Kind::AnyRelation).with_name("table"),
        Argument::scalar("ts_column", Type::String),
        Argument::scalar("bucket_width", Type::Interval),
        Argument::scalar("partitioning_columns", Type::Array(Type::String.into()))
            .optional(Some(r::Value::Array(Vec::new()))),
        Argument::scalar("value_columns", methods).optional(Some(r::Value::Null)),
        Argument::new(Kind::AnyScalar)
            .with_name("origin")
            .optional(Some(r::Value::Null)),
        Argument::scalar("ignore_null_values", Type::Bool).optional(Some(r::Value::Bool(true))),
    ]
}

pub(super) fn resolve(call: Arguments<'_>) -> Result<(r::GapFillCall, Vec<Column>)> {
    for index in 1..call.0.len() {
        let number = index + 1;
        match call.literal(index) {
            None if index != BUCKET_WIDTH => {
                reject!("Argument {number} must a literal");
            }
            Some(r::Value::Null)
                if matches!(index, TIME_COLUMN | BUCKET_WIDTH | IGNORE_NULL_VALUES) =>
            {
                reject!("Argument {number} must be non-NULL");
            }
            _ => {}
        }
    }
    let input = &call.input().schema;
    let time_name = call
        .string(TIME_COLUMN)
        .expect("the signature requires a string");
    let time_index = column_index(input, time_name)?;
    let time_type = &input[time_index].ty;
    if !matches!(time_type, Type::Timestamp | Type::Datetime | Type::Date) {
        reject!("Column {time_name} is not of TIMESTAMP, DATE or DATETIME type");
    }
    if let Some(origin) = call.expr(ORIGIN)
        && !origin.is_null_literal()
        && origin.ty() != time_type
    {
        reject!(
            "Type of origin argument ({}) doesn't match time column type ({})",
            origin.ty().short_type_name(),
            time_type.short_type_name()
        );
    }

    let mut used = vec![time_index];
    let partitions = partitions(call, input, &mut used)?;
    let values = values(call, input, &mut used)?;
    let resolved = r::GapFillCall {
        time: time_index,
        partitions,
        values,
        ignore_null_values: call.literal(IGNORE_NULL_VALUES) == Some(&r::Value::Bool(true)),
    };
    let result = resolved.positions().map(|index| input[index].clone());
    let result = result.collect();
    Ok((resolved, result))
}

fn partitions(call: Arguments<'_>, input: &[Column], used: &mut Vec<usize>) -> Result<Vec<usize>> {
    let names = array(call, PARTITIONING_COLUMNS)
        .iter()
        .map(|value| match value {
            r::Value::String(name) => Ok(name.as_str()),
            _ => reject!("Unexpected NULL element"),
        })
        .collect::<Result<Vec<_>>>()?;
    check_duplicates(&names, "partitioning")?;
    names
        .into_iter()
        .map(|name| {
            let index = column_index(input, name)?;
            if let Some(description) = types::unpartitionable_description(&input[index].ty) {
                reject!("Column {name} ({description}) is not allowed for partitioning");
            }
            use_once(index, name, used)
        })
        .collect()
}

fn values(
    call: Arguments<'_>,
    input: &[Column],
    used: &mut Vec<usize>,
) -> Result<Vec<r::GapFillValue>> {
    if call.literal(VALUE_COLUMNS) == Some(&r::Value::Null) {
        let others = (0..input.len()).filter(|index| !used.contains(index));
        let method = r::GapFillMethod::Null;
        return Ok(others
            .map(|column| r::GapFillValue { column, method })
            .collect());
    }
    let values = array(call, VALUE_COLUMNS)
        .iter()
        .map(value_method)
        .collect::<Result<Vec<_>>>()?;
    let names: Vec<_> = values.iter().map(|(name, _)| *name).collect();
    check_duplicates(&names, "value")?;
    values
        .into_iter()
        .map(|(name, method)| {
            let index = column_index(input, name)?;
            let ty = &input[index].ty;
            if method == r::GapFillMethod::Linear && !ty.is_numeric() {
                reject!(
                    "Column {name} ({}) is not allowed for linear interpolation. Only columns with \
                     numeric types are allowed",
                    ty.external_name()
                );
            }
            let column = use_once(index, name, used)?;
            Ok(r::GapFillValue { column, method })
        })
        .collect()
}

pub(super) fn check(call: &r::GapFillCall, arguments: Arguments<'_>) -> Result<()> {
    let input = &arguments.input().schema;
    let time_type = &input[call.time].ty;
    let Some(width) = arguments.expr(BUCKET_WIDTH).and_then(interval_literal) else {
        reject!("Argument 3 must be a valid INTERVAL literal");
    };
    if let Some(reason) = invalid_width(time_type, width) {
        reject!("{reason}");
    }
    for (index, name) in call
        .partitions
        .iter()
        .zip(array(arguments, PARTITIONING_COLUMNS))
    {
        if let r::Value::String(name) = name
            && let ty @ (Type::Array(_) | Type::Struct(_)) = &input[*index].ty
        {
            reject!(
                "Column {name} ({}) is not allowed for partitioning",
                ty.external_name()
            );
        }
    }
    Ok(())
}

fn array(call: Arguments<'_>, index: usize) -> &[r::Value] {
    match call.literal(index) {
        Some(r::Value::Array(values)) => values,
        Some(r::Value::Null) => &[],
        _ => unreachable!("the signature requires an array"),
    }
}

fn value_method(value: &r::Value) -> Result<(&str, r::GapFillMethod)> {
    let r::Value::Struct(fields) = value else {
        reject!("Unexpected NULL element");
    };
    let r::Value::String(name) = &fields[0] else {
        reject!("Unexpected NULL column name");
    };
    let r::Value::String(method) = &fields[1] else {
        reject!("Unexpected NULL gap filling method");
    };
    let method = match method.to_ascii_lowercase().as_str() {
        "null" => r::GapFillMethod::Null,
        "locf" => r::GapFillMethod::LastObserved,
        "linear" => r::GapFillMethod::Linear,
        _ => reject!("Unsupported gap filling method '{method}'"),
    };
    Ok((name, method))
}

fn check_duplicates(names: &[&str], kind: &str) -> Result<()> {
    let mut seen = NameSet::default();
    match names.iter().find(|name| !seen.insert(name)) {
        Some(name) => reject!("Duplicate column {name} in {kind} columns"),
        None => Ok(()),
    }
}

fn use_once(index: usize, name: &str, used: &mut Vec<usize>) -> Result<usize> {
    if used.contains(&index) {
        reject!(
            "Column {name} can only be used once, either as a time, partitioning, or value column"
        );
    }
    used.push(index);
    Ok(index)
}

pub(super) fn interval_literal(expr: &r::Expr) -> Option<interval::Interval> {
    match expr {
        r::Expr::Literal {
            value: r::Value::Interval(interval),
            ..
        } => Some(*interval),
        r::Expr::FunctionCall {
            function: Function::Builtin(BuiltinFunction::InternalInterval),
            args,
            ..
        } => interval_of_parts(args),
        _ => None,
    }
}

/// The interval of a literal count and date part.
pub(super) fn interval_of_parts(args: &[r::Expr]) -> Option<interval::Interval> {
    let [
        r::Expr::Literal {
            value: r::Value::Int64(count),
            ..
        },
        r::Expr::Literal {
            value: r::Value::DatePart(part),
            ..
        },
    ] = args
    else {
        return None;
    };
    interval::from_integer(*count, *part).ok()
}

fn invalid_width(ty: &Type, width: interval::Interval) -> Option<&'static str> {
    let (months, days, nanos) = (width.months(), width.days(), width.nanos());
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
