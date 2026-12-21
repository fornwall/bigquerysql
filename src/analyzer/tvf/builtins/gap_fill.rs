use crate::analyzer::{Analyzer, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::rejection_priority::RejectionPriority;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::encoding::interval;
use crate::error::Result;
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;
use crate::types::{StructField, Type};

pub(super) fn signature() -> TableValuedFunctionSignature {
    let methods = Type::Array(
        Type::Struct(
            vec![
                StructField {
                    name: None,
                    ty: Type::String,
                },
                StructField {
                    name: None,
                    ty: Type::String,
                },
            ]
            .into(),
        )
        .into(),
    );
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
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
) -> Result<Vec<Column>> {
    let invalid = |reason: String| super::invalid(tvf, B::GapFill, &reason);
    let expressions: Vec<&r::Expr> = arguments
        .iter()
        .skip(1)
        .map(|argument| {
            argument
                .as_expr()
                .expect("the signature requires scalar arguments")
        })
        .collect();
    for (index, expr) in expressions.iter().enumerate() {
        let argument_number = index + 2;
        let r::Expr::Literal { value, .. } = expr else {
            if argument_number == 3 {
                continue;
            }
            return Err(invalid(format!(
                "Argument {argument_number} must a literal"
            )));
        };
        if *value == r::Value::Null && matches!(argument_number, 2 | 3 | 7) {
            return Err(invalid(format!(
                "Argument {argument_number} must be non-NULL"
            )));
        }
    }
    let r::ConcreteTvfArgument::Relation(input) = &concrete[0] else {
        unreachable!("the signature requires a relation")
    };
    let r::Expr::Literal {
        value: r::Value::String(time_name),
        ..
    } = expressions[0]
    else {
        unreachable!("the time column name is a non-NULL string literal")
    };
    let time_index = super::range::column_index(input, time_name).map_err(invalid)?;
    let time_type = input[time_index].ty();
    if !matches!(time_type, Type::Timestamp | Type::Datetime | Type::Date) {
        return Err(invalid(format!(
            "Column {time_name} is not of TIMESTAMP, DATE or DATETIME type"
        )));
    }
    let r::Expr::Literal {
        value: origin,
        ty: origin_type,
        ..
    } = expressions[4]
    else {
        unreachable!("origin is a literal")
    };
    if *origin != r::Value::Null && origin_type != time_type {
        return Err(invalid(format!(
            "Type of origin argument ({}) doesn't match time column type ({})",
            origin_type.short_type_name(),
            time_type.short_type_name()
        )));
    }

    let partitions = string_array(expressions[2]).map_err(invalid)?;
    check_duplicates(&partitions, "partitioning").map_err(invalid)?;
    let mut output = vec![input[time_index].clone()];
    let mut used = vec![time_index];
    let mut partition_rejection = None;
    for name in partitions {
        let index = super::range::column_index(input, name).map_err(invalid)?;
        let ty = input[index].ty();
        if let Some(description) = types::unpartitionable_description(ty) {
            return Err(invalid(format!(
                "Column {name} ({description}) is not allowed for partitioning"
            )));
        }
        if matches!(ty, Type::Array(_) | Type::Struct(_)) {
            partition_rejection.get_or_insert_with(|| {
                format!(
                    "Column {name} ({}) is not allowed for partitioning",
                    ty.external_name()
                )
            });
        }
        add_column(input, index, name, &mut used, &mut output).map_err(invalid)?;
    }
    let values = value_methods(expressions[3]).map_err(invalid)?;
    check_duplicates(
        &values.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        "value",
    )
    .map_err(invalid)?;
    for (name, method) in values {
        let index = super::range::column_index(input, name).map_err(invalid)?;
        let ty = input[index].ty();
        if method.eq_ignore_case("linear") && !ty.is_numeric() {
            return Err(invalid(format!(
                "Column {name} ({}) is not allowed for linear interpolation. Only columns with \
                 numeric types are allowed",
                ty.external_name()
            )));
        }
        add_column(input, index, name, &mut used, &mut output).map_err(invalid)?;
    }
    match interval_literal(expressions[1]) {
        Some(width) => {
            if let Some(reason) = invalid_width(time_type, width) {
                analyzer
                    .collected_rejections
                    .note(RejectionPriority::BuiltinTvf, reason);
            }
        }
        None => analyzer.collected_rejections.note(
            RejectionPriority::BuiltinTvf,
            "Argument 3 must be a valid INTERVAL literal",
        ),
    }
    if let Some(reason) = partition_rejection {
        analyzer
            .collected_rejections
            .note(RejectionPriority::BuiltinTvf, reason);
    }
    Ok(output)
}

fn string_array(expr: &r::Expr) -> std::result::Result<Vec<&str>, String> {
    let r::Expr::Literal { value, .. } = expr else {
        unreachable!("the caller requires a literal")
    };
    match value {
        r::Value::Null => Ok(Vec::new()),
        r::Value::Array(values) => values
            .iter()
            .map(|value| match value {
                r::Value::String(name) => Ok(name.as_str()),
                r::Value::Null => Err("Unexpected NULL element".into()),
                _ => unreachable!("the signature requires string elements"),
            })
            .collect(),
        _ => unreachable!("the signature requires an array"),
    }
}

fn value_methods(expr: &r::Expr) -> std::result::Result<Vec<(&str, &str)>, String> {
    let r::Expr::Literal { value, .. } = expr else {
        unreachable!("the caller requires a literal")
    };
    let values = match value {
        r::Value::Null => return Ok(Vec::new()),
        r::Value::Array(values) => values,
        _ => unreachable!("the signature requires an array"),
    };
    values
        .iter()
        .map(|value| {
            let fields = match value {
                r::Value::Null => return Err("Unexpected NULL element".into()),
                r::Value::Struct(fields) => fields,
                _ => unreachable!("the signature requires struct elements"),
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
            Ok((name.as_str(), method.as_str()))
        })
        .collect()
}

fn check_duplicates(names: &[&str], kind: &str) -> std::result::Result<(), String> {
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
) -> std::result::Result<(), String> {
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
