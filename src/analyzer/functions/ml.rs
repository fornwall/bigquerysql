//! The checks and result types of the `ML.` functions.

use super::argument_check::{Arguments, literal, string};
use super::argument_type::BuiltinArgumentType as A;
use super::matcher::input_argument_type;
use crate::analyzer::types::{is_literal, is_untyped_null};
use crate::ascii::{AsciiCase as _, NameSet};
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::{StructField, Type};

fn name(call: &Arguments<'_>) -> String {
    call.function.name().to_upper()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VectorKind {
    Dense,
    Int64,
    String,
}

fn vector_kind(ty: &Type) -> Option<VectorKind> {
    let Type::Array(element) = ty else {
        return None;
    };
    if element.is_numeric() {
        return Some(VectorKind::Dense);
    }
    let Type::Struct(fields) = element.as_ref() else {
        return None;
    };
    if fields.len() != 2 || !fields[1].ty.is_numeric() {
        return None;
    }
    match fields[0].ty {
        Type::Int64 => Some(VectorKind::Int64),
        Type::String => Some(VectorKind::String),
        _ => None,
    }
}

/// The first argument has the type of its parameter without a coercion.
pub(super) fn exact_input(call: &Arguments<'_>) -> Result<()> {
    let expected = call.function.signatures()[0].params[0].ty.concrete();
    let given = input_argument_type(&call.args[0]);
    if given == expected {
        return Ok(());
    }
    Err(invalid!(
        call.span,
        "The 1st argument of {} should be {}, but is {}",
        name(call),
        expected.short_type_name(),
        given.short_type_name()
    ))
}

/// The first argument, which the error calls `subject`, is no literal.
pub(super) fn not_constant(call: &Arguments<'_>, subject: &str) -> Result<()> {
    if is_literal(&call.args[0]) {
        reject!(
            call.span,
            "The {subject} of {} cannot be a constant",
            name(call)
        );
    }
    Ok(())
}

pub(super) fn encoder(call: &Arguments<'_>) -> Result<()> {
    exact_input(call)?;
    not_constant(call, "1st argument")
}

pub(super) fn one_hot_encoder(call: &Arguments<'_>) -> Result<()> {
    encoder(call)?;
    let dropped = call.args.get(1).and_then(string);
    match dropped.map(str::to_ascii_lowercase) {
        Some(drop) if !matches!(&*drop, "none" | "most_frequent") => Err(invalid!(
            call.span,
            "ML.ONE_HOT_ENCODER's 2nd argument can only be 'none' or 'most_frequent', but is {drop}"
        )),
        _ => Ok(()),
    }
}

pub(super) fn robust_scaler(call: &Arguments<'_>) -> Result<()> {
    not_constant(call, "1st argument")?;
    let Some(r::Expr::Literal {
        value: r::Value::Array(range),
        has_explicit_type: false,
        ..
    }) = call.args.get(1)
    else {
        return Ok(());
    };
    let problem = match range[..] {
        [r::Value::Int64(min), r::Value::Int64(max)] if min < 1 || min >= max || max > 99 => {
            format!("should be 0 < q_min <  q_max < 100, but is q_min: {min}, q_max: {max}.")
        }
        [] | [r::Value::Int64(_), r::Value::Int64(_)] => return Ok(()),
        [_, _] => "can only contain valid non-NULL INT64.".to_owned(),
        _ => format!(
            "should be a non-null 2-elements ARRAY<INT64>, but its length is {}.",
            range.len()
        ),
    };
    Err(invalid!(
        call.span,
        "The quantile_range of ML.ROBUST_SCALER {problem}"
    ))
}

pub(super) fn imputer(call: &Arguments<'_>) -> Result<()> {
    not_constant(call, "1st argument")?;
    let strategy = string(&call.args[1]).map(str::to_ascii_lowercase);
    match strategy.as_deref() {
        Some("mean" | "median") if *call.args[0].ty() == Type::String => Err(invalid!(
            call.span,
            "The 'mean' and 'median' of ML.IMPUTER can only be used with numerical input, but is \
             used with STRING"
        )),
        None | Some("mean" | "median" | "most_frequent") => Ok(()),
        Some(strategy) => Err(invalid!(
            call.span,
            "The strategy of ML.IMPUTER should be among 'mean', 'median' and 'most_frequent', but \
             is {strategy}"
        )),
    }
}

pub(super) fn bucketize(call: &Arguments<'_>) -> Result<()> {
    let points = &call.args[1];
    let required = if !matches!(points.ty(), Type::Array(element) if element.is_numeric()) {
        "numerical"
    } else if matches!(literal(points), Some(r::Value::Array(points)) if points.is_empty()) {
        "non-empty"
    } else {
        return Ok(());
    };
    Err(invalid!(
        call.span,
        "Argument 2 to ML.BUCKETIZE should be {required} array"
    ))
}

pub(super) fn lp_norm(call: &Arguments<'_>) -> Result<()> {
    if vector_kind(input_argument_type(&call.args[0])).is_some() {
        return Ok(());
    }
    Err(invalid!(
        call.span,
        "The 1st input of ML.LP_NORM should be ARRAY<NUMERICAL>, ARRAY<STRUCT<INT64, NUMERICAL>> \
         or ARRAY<STRUCT<STRING, NUMERICAL>> type."
    ))
}

pub(super) fn distance(call: &Arguments<'_>) -> Result<()> {
    let first = vector_kind(call.args[0].ty());
    if first.is_some()
        && first == vector_kind(call.args[1].ty())
        && !call.args.iter().take(2).any(is_untyped_null)
    {
        return Ok(());
    }
    Err(invalid!(
        call.span,
        "Argument 1 and argument 2 to ML.DISTANCE should be both ARRAY<NUMERICAL> types or both \
         ARRAY<STRUCT<INT64, NUMERICAL>> types or both ARRAY<STRUCT<STRING, NUMERICAL>> types."
    ))
}

pub(super) fn normalized(call: &Arguments<'_>) -> Result<Type> {
    let vector = input_argument_type(&call.args[0]);
    let ty = match vector_kind(vector) {
        Some(VectorKind::Dense) => A::ArrayFloat64,
        Some(VectorKind::Int64) => A::MlSparse,
        Some(VectorKind::String) => A::ArrayIndexValue,
        None => reject!(
            call.span,
            "Argument 1 to ML.NORMALIZER should be of type ARRAY<numerical>, ARRAY<STRUCT<INT64, \
             numerical>> or ARRAY<STRUCT<STRING, numerical>>, but is {}.",
            vector.short_type_name()
        ),
    };
    Ok(ty.concrete().clone())
}

/// The `STRUCT` with a field for each combination of the argument's fields.
pub(super) fn expansion(call: &Arguments<'_>) -> Result<Type> {
    let (args, span) = (call.args, call.span);
    let name = name(call);
    let Type::Struct(fields) = args[0].ty() else {
        unreachable!("the signature requires STRUCT")
    };
    let cross = call.function == BuiltinFunction::MlFeatureCross;
    if (cross && !(2..=10).contains(&fields.len())) || (!cross && !(1..=10).contains(&fields.len()))
    {
        let message = if cross {
            "Argument 1 STRUCT to ML.FEATURE_CROSS must have at least 2 and at most 10 fields"
        } else {
            "Argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should contain more than 0 and less than 10 \
             fields"
        };
        reject!(span, "{message}");
    }
    let mut names = Vec::with_capacity(fields.len());
    let mut seen = NameSet::default();
    for (index, field) in fields.iter().enumerate() {
        let Some(field_name) = field.name.as_deref().filter(|name| !name.is_empty()) else {
            reject!(
                span,
                "Field {index} in the argument 1 STRUCT to {name} should be explicitly assigned a \
                 name"
            );
        };
        if cross
            && !matches!(
                field.ty,
                Type::String | Type::Bool | Type::Date | Type::Datetime
            )
        {
            reject!(
                span,
                "{} type of field {index} in the argument 1 STRUCT to ML.FEATURE_CROSS is not \
                 supported. Currently the function supports STRING, BOOL, DATE, DATETIME types. \
                 For other types, please CAST to STRING first",
                field.ty
            );
        }
        if !cross && !field.ty.is_numeric() {
            reject!(
                span,
                "Field {index} in the argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should be of \
                 numerical type"
            );
        }
        if !seen.insert(field_name) {
            reject!(
                span,
                "Duplicate field '{field_name}' is not allowed in the argument 1 STRUCT to {name}"
            );
        }
        names.push(field_name);
    }
    let degree = match args.get(1) {
        None => 2,
        Some(expr) => match literal(expr) {
            Some(r::Value::Int64(degree)) => *degree,
            _ => {
                return Err(Error::unsupported(format!(
                    "{name} with a degree whose value is unavailable during analysis"
                )));
            }
        },
    };
    assert!(
        (2..=4).contains(&degree),
        "degree constraints run before result construction"
    );
    fn visit<'a>(
        names: &[&'a str],
        cross: bool,
        degree: usize,
        start: usize,
        path: &mut Vec<&'a str>,
        out: &mut Vec<StructField>,
    ) {
        for index in start..names.len() {
            path.push(names[index]);
            if !cross || path.len() > 1 {
                out.push(StructField::named(
                    path.join("_"),
                    if cross { Type::String } else { Type::Float64 },
                ));
            }
            if path.len() < degree {
                visit(names, cross, degree, index + usize::from(cross), path, out);
            }
            path.pop();
        }
    }
    let mut output = Vec::new();
    visit(
        &names,
        cross,
        degree as usize,
        0,
        &mut Vec::new(),
        &mut output,
    );
    Ok(Type::Struct(output.into()))
}
