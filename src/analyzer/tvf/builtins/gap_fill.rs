use super::range_sessionize::column_index;
use super::{Call, Identity};
use crate::analyzer::types;
use crate::ascii::NameSet;
use crate::catalog::Column;
use crate::encoding::interval;
use crate::error::Result;
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

const PARTITIONING_COLUMNS: &str = "partitioning_columns";

pub(super) fn resolve(call: Call<'_>) -> Result<(Identity, Vec<Column>)> {
    for (index, argument) in call.arguments.iter().enumerate() {
        let number = index + 1;
        match argument.as_expr().map(r::Expr::as_literal) {
            Some(None) if number != 3 => reject!("Argument {number} must a literal"),
            Some(Some(r::Value::Null)) if matches!(number, 2 | 3 | 7) => {
                reject!("Argument {number} must be non-NULL")
            }
            _ => {}
        }
    }
    let input = call.table();
    let time_name = call
        .string("ts_column")
        .expect("the signature requires a string");
    let time_index = column_index(input, time_name)?;
    let time_type = &input[time_index].ty;
    if !matches!(time_type, Type::Timestamp | Type::Datetime | Type::Date) {
        reject!("Column {time_name} is not of TIMESTAMP, DATE or DATETIME type");
    }
    if let Some(origin) = call.argument("origin")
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
    let ignore_null_values = call.argument("ignore_null_values");
    let resolved = r::GapFillCall {
        time: time_index,
        partitions,
        values,
        ignore_null_values: ignore_null_values.and_then(r::Expr::as_literal)
            != Some(&r::Value::Bool(false)),
    };
    let columns = resolved.positions().map(|index| input[index].clone());
    let columns = columns.collect();
    Ok((Identity::GapFill(resolved), columns))
}

fn partitions(call: Call<'_>, input: &[Column], used: &mut Vec<usize>) -> Result<Vec<usize>> {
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

fn values(call: Call<'_>, input: &[Column], used: &mut Vec<usize>) -> Result<Vec<r::GapFillValue>> {
    if call.argument("value_columns").is_none() {
        let others = (0..input.len()).filter(|index| !used.contains(index));
        let method = r::GapFillMethod::Null;
        return Ok(others
            .map(|column| r::GapFillValue { column, method })
            .collect());
    }
    let values = array(call, "value_columns")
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

pub(super) fn check(columns: &r::GapFillCall, call: Call<'_>) -> Result<()> {
    let input = call.table();
    let time_type = &input[columns.time].ty;
    let Some(width) = call.argument("bucket_width").and_then(interval_literal) else {
        reject!("Argument 3 must be a valid INTERVAL literal");
    };
    if let Some(reason) = invalid_width(time_type, width) {
        reject!("{reason}");
    }
    let names = array(call, PARTITIONING_COLUMNS);
    for (index, name) in columns.partitions.iter().zip(names) {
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

fn array<'a>(call: Call<'a>, name: &str) -> &'a [r::Value] {
    match call.argument(name).and_then(r::Expr::as_literal) {
        Some(r::Value::Array(values)) => values,
        _ => &[],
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
        _ => match expr.as_builtin_call()? {
            (BuiltinFunction::InternalInterval, args) => interval_of_parts(args),
            _ => None,
        },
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
