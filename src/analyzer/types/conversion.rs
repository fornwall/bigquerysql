use super::coercion::{coerces_implicitly, is_float_literal_coercion, is_literal_only_coercion};
use super::literal::{
    collapse_explicit_literal_struct, is_error_call, is_untyped_null, lit, retype_error_call,
};
use crate::analyzer::value::{
    FoldEnv, Folded, fold_cast, fold_float_image_to_decimal, literal_debug_string,
    zone_database_unsupported,
};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::{EnumType, Type};

pub(in crate::analyzer) fn coerce_null(e: r::Expr, target: &Type, env: FoldEnv<'_>) -> r::Expr {
    if is_untyped_null(&e) {
        lit(r::Value::Null, target.clone())
    } else if is_error_call(&e) && e.ty() != target {
        retype_error_call(e, target, false)
    } else if let Some(inferred) = env.infer_undeclared_parameter(&e, target) {
        inferred
    } else {
        e
    }
}

pub(in crate::analyzer) fn add_cast_or_convert_literal(
    e: r::Expr,
    target: &Type,
    env: FoldEnv<'_>,
    at: Option<Span>,
) -> Result<r::Expr> {
    if is_untyped_null(&e) {
        return Ok(lit(r::Value::Null, target.clone()));
    }
    if e.ty().equals(target) {
        return Ok(e);
    }
    if let Some(inferred) = env.infer_undeclared_parameter(&e, target) {
        return Ok(inferred);
    }
    if is_error_call(&e) {
        return Ok(retype_error_call(e, target, false));
    }
    let e = match (e, target) {
        (r::Expr::MakeStruct { fields, ty }, Type::Struct(target_fields)) => {
            if fields.len() != target_fields.len() {
                return Err(a_struct_coercion_needs_equal_field_counts(&ty, target));
            }
            let mut coerced: Vec<r::Expr> = Vec::with_capacity(fields.len());
            for (index, (field, target_field)) in
                fields.into_iter().zip(target_fields.iter()).enumerate()
            {
                coerced.push(add_cast_or_convert_literal(
                    field,
                    &target_field.ty,
                    env.without_struct_field_spans(),
                    env.struct_field_span(at, index),
                )?);
            }
            return Ok(collapse_explicit_literal_struct(coerced, target.clone()));
        }
        (e, _) => e,
    };
    if let r::Expr::Literal {
        value,
        has_explicit_type,
        float_literal_id,
        ..
    } = &e
    {
        let converted = match (value, target) {
            (r::Value::String(name), Type::Enum(enum_type)) => {
                folded_cast_value(&e, target, env, || {
                    enum_literal_coercion_failure(at, name, enum_type, target)
                })?
            }
            (r::Value::Int64(number), Type::Enum(_)) => {
                let image = number.to_string();
                folded_cast_value(&e, target, env, || cast_failure(at, &image, target))?
            }
            (r::Value::Int64(v), Type::Int32) if i32::try_from(*v).is_ok() => r::Value::Int64(*v),
            (r::Value::Int64(v), Type::Uint32) if u32::try_from(*v).is_ok() => r::Value::Int64(*v),
            (r::Value::Int64(v), Type::Uint64) if *v >= 0 => r::Value::Int64(*v),
            (r::Value::Int64(v), Type::Int64) => r::Value::Int64(*v),
            (r::Value::Int64(v), Type::Float32) => r::Value::Float64(f64::from(*v as f32)),
            (r::Value::Int64(v), Type::Int32 | Type::Uint32 | Type::Uint64) => {
                return Err(cast_failure(at, &v.to_string(), target));
            }
            (r::Value::Null, _) => r::Value::Null,
            (r::Value::Struct(_) | r::Value::Array(_), _) if e.ty().equivalent(target) => {
                value.clone()
            }
            (r::Value::Struct(values), Type::Struct(target_fields))
                if values.len() == target_fields.len() =>
            {
                let Type::Struct(source_fields) = e.ty() else {
                    unreachable!("a struct value's literal carries a STRUCT type")
                };
                let mut converted: Vec<r::Value> = Vec::with_capacity(values.len());
                for ((field_value, source), target_field) in values
                    .iter()
                    .zip(source_fields.iter())
                    .zip(target_fields.iter())
                {
                    let field = lit(field_value.clone(), source.ty.clone());
                    let converted_field =
                        add_cast_or_convert_literal(field, &target_field.ty, env, at).map_err(
                            |error| {
                                if error.analysis_kind() == Some(AnalysisKind::TypeMismatch) {
                                    cast_failure(at, &literal_debug_string(value, e.ty()), target)
                                } else {
                                    error
                                }
                            },
                        )?;
                    match converted_field {
                        r::Expr::Literal { value, .. } => converted.push(value),
                        _ => return Err(unsupported_literal_coercion(e.ty(), target)),
                    }
                }
                r::Value::Struct(converted)
            }
            (r::Value::Array(elements), Type::Array(_))
                if elements.is_empty() && !has_explicit_type =>
            {
                r::Value::Array(Vec::new())
            }
            (r::Value::Array(elements), Type::Json)
                if elements.is_empty() && !has_explicit_type =>
            {
                r::Value::Json("[]".to_owned())
            }
            (r::Value::Array(elements), _) if elements.is_empty() && !has_explicit_type => {
                return Err(cast_failure(at, "[]", target));
            }
            (r::Value::String(image), _)
                if !has_explicit_type && is_literal_only_coercion(e.ty(), target) =>
            {
                folded_cast_value(&e, target, env, || {
                    cast_failure(at, &format!("{image:?}"), target)
                })?
            }
            (r::Value::Float64(v), Type::Numeric | Type::BigNumeric)
                if !has_explicit_type && *e.ty() == Type::Float64 =>
            {
                decimal_of_a_written_float(&e, *v, *float_literal_id, target, env)?
            }
            _ if !has_explicit_type && is_float_literal_coercion(e.ty(), target) => {
                return Err(unported_float32_literal_coercion());
            }
            _ => {
                if !coerces_implicitly(e.ty(), target) {
                    return Err(unsupported_literal_coercion(e.ty(), target));
                }
                folded_cast_value(&e, target, env, || {
                    unsupported_literal_coercion(e.ty(), target)
                })?
            }
        };
        return Ok(r::Expr::Literal {
            value: converted,
            ty: target.clone(),
            has_explicit_type: *has_explicit_type,
            float_literal_id: r::FloatLiteralId::default(),
        });
    }
    let collation = e.value_collation();
    let collation = if collation.is_compatible_with(target) {
        collation
    } else {
        Default::default()
    };
    Ok(r::Expr::collated_cast(e, target.clone(), collation))
}

pub(in crate::analyzer) fn add_cast_or_convert_literal_with_collation(
    expr: r::Expr,
    target: &Type,
    collation: crate::types::Collation,
    env: FoldEnv<'_>,
    at: Option<Span>,
) -> Result<r::Expr> {
    let mut expr = add_cast_or_convert_literal(expr, target, env, at)?;
    if expr.value_collation() == collation {
        return Ok(expr);
    }
    if let r::Expr::Cast {
        collation: cast_collation,
        ..
    } = &mut expr
    {
        *cast_collation = collation;
        return Ok(expr);
    }
    Ok(r::Expr::collated_cast(expr, target.clone(), collation))
}

fn decimal_of_a_written_float(
    e: &r::Expr,
    value: f64,
    float_literal_id: r::FloatLiteralId,
    target: &Type,
    env: FoldEnv<'_>,
) -> Result<r::Value> {
    if let Some(spelling) = env.float_literal_spelling(float_literal_id) {
        return fold_float_image_to_decimal(&spelling, target)
            .ok_or_else(|| no_decimal_value_for_the_written_image(&spelling, target));
    }
    folded_cast_value(e, target, env, || {
        no_decimal_value_for_the_written_image(&crate::encoding::double::render(value), target)
    })
}

pub(in crate::analyzer) fn folded_cast_value(
    e: &r::Expr,
    target: &Type,
    env: FoldEnv<'_>,
    on_failure: impl FnOnce() -> Error,
) -> Result<r::Value> {
    match fold_cast(e, target, env) {
        Folded::To(converted) => Ok(converted),
        Folded::NeedsZoneDatabase(zone) => Err(zone_database_unsupported(&zone, target)),
        Folded::FailedFieldsNulled(_) | Folded::Failed | Folded::Unmodelled => Err(on_failure()),
    }
}

fn a_struct_coercion_needs_equal_field_counts(from: &Type, to: &Type) -> Error {
    Error::unsupported(format!(
        "coercing {from} to {to} field by field (upstream RET_CHECKs the two field counts before \
         it casts any field, and the service answers `No matching signature` rather than dropping \
         or inventing one)"
    ))
}

fn unsupported_literal_coercion(from: &Type, to: &Type) -> Error {
    Error::unsupported(format!(
        "implicit coercion of a literal from {from} to {to} (no {to} value model)"
    ))
}

pub(in crate::analyzer) fn cast_failure(at: Option<Span>, image: &str, target: &Type) -> Error {
    cast_failure_with_trailer(at, image, target, String::new())
}

fn cast_failure_with_trailer(
    at: Option<Span>,
    image: &str,
    target: &Type,
    trailer: String,
) -> Error {
    let target = target.short_type_name();
    match at {
        Some(span) => Error::type_mismatch(
            Some(span),
            format!("Could not cast literal {image} to type {target}{trailer}"),
        ),
        None => Error::unsupported(format!(
            "the literal {image} does not fit {target} (upstream's `Could not cast literal \
             {image} to type {target}{trailer}` is positioned at the literal, and this coercion \
             was reached from a site that threads no span)"
        )),
    }
}

fn enum_literal_coercion_failure(
    at: Option<Span>,
    name: &str,
    enum_type: &EnumType,
    target: &Type,
) -> Error {
    let mut trailer = String::new();
    if let Some(suggestion) = crate::analyzer::expr::suggestion::closest_enum_value(
        name,
        enum_type.values().iter().map(|value| value.name.as_str()),
    ) {
        trailer.push_str(&format!("; Did you mean '{suggestion}'?"));
        if suggestion.eq_ignore_ascii_case(name) {
            trailer.push_str(" (Note: ENUM values are case sensitive)");
        }
    }
    cast_failure_with_trailer(at, &format!("{name:?}"), target, trailer)
}

pub(in crate::analyzer) fn unported_float32_literal_coercion() -> Error {
    Error::unsupported(
        "coercing a FLOAT64 literal to FLOAT32 (no FLOAT32 value model; the type is not \
         BigQuery's and is only reachable through a catalog column)",
    )
}

fn no_decimal_value_for_the_written_image(image: &str, target: &Type) -> Error {
    Error::unsupported(format!(
        "the literal {image} has no {target} value; the service answers `Invalid {target} value: \
         {image}` with no position, GoogleSQL raising it as an evaluation error \
         (`public/numeric_value.cc`'s `MakeEvalError`, propagated verbatim by \
         `analyzer/function_resolver.cc`'s literal coercion), and an unpositioned sentence is \
         `product/post_resolver/`'s to raise, which a coercion that cannot finish never reaches"
    ))
}
