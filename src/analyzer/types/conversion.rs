use super::coercion::{coerces_implicitly, is_literal_only_coercion};
use super::literal::{
    collapse_explicit_literal_struct, is_error_call, is_untyped_null, retype_error_call,
};
use crate::analyzer::value::{
    CastFailure, FoldEnv, cast_needs_zone_offsets, decimal_value, fold_cast, literal_debug_string,
};
use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::{EnumType, Type};
use std::fmt::Write as _;

pub(crate) fn coerce_null(e: r::Expr, target: &Type, env: FoldEnv<'_>) -> r::Expr {
    if is_untyped_null(&e) {
        r::Expr::literal(r::Value::Null, target.clone())
    } else if is_error_call(&e) && e.ty() != target {
        retype_error_call(e, target, false)
    } else if let Some(inferred) = env.infer_undeclared_parameter(&e, target) {
        inferred
    } else {
        e
    }
}

pub(crate) fn add_cast_or_convert_literal(
    e: r::Expr,
    target: &Type,
    env: FoldEnv<'_>,
    at: Option<Span>,
) -> Result<r::Expr> {
    if is_untyped_null(&e) {
        return Ok(r::Expr::literal(r::Value::Null, target.clone()));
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
                return Err(unsupported_coercion(&ty, target));
            }
            let mut coerced: Vec<r::Expr> = Vec::with_capacity(fields.len());
            for (index, (field, target_field)) in
                fields.into_iter().zip(target_fields.iter()).enumerate()
            {
                let at = env.struct_field_span(at, index);
                let env = env.without_struct_field_spans();
                let field = add_cast_or_convert_literal(field, &target_field.ty, env, at);
                coerced.push(field.map_err(|error| error.or_at(at))?);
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
                    enum_literal_coercion_failure(
                        name,
                        enum_type,
                        cast_failure(at, value, e.ty(), target),
                    )
                })?
            }
            (r::Value::Int64(v), Type::Int64) => r::Value::Int64(*v),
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
                    let field = r::Expr::literal(field_value.clone(), source.ty.clone());
                    let converted_field =
                        add_cast_or_convert_literal(field, &target_field.ty, env, at).map_err(
                            |error| {
                                if error.is_unsupported() {
                                    error
                                } else {
                                    cast_failure(at, value, e.ty(), target)
                                }
                            },
                        )?;
                    match converted_field {
                        r::Expr::Literal { value, .. } => converted.push(value),
                        _ => return Err(unsupported_coercion(e.ty(), target)),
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
                return Err(cast_failure(at, value, e.ty(), target));
            }
            // Of all that takes an INT64, the value of an INTERVAL argument alone takes a STRING.
            (r::Value::String(_), _)
                if *target == Type::Int64
                    || !has_explicit_type && is_literal_only_coercion(e.ty(), target) =>
            {
                folded_cast_value(&e, target, env, || cast_failure(at, value, e.ty(), target))?
            }
            (r::Value::Float64(v), Type::Numeric | Type::BigNumeric)
                if !has_explicit_type && *e.ty() == Type::Float64 =>
            {
                decimal_of_float_literal(&e, *v, *float_literal_id, target, env)?
            }
            _ => {
                if !coerces_implicitly(e.ty(), target) {
                    return Err(unsupported_coercion(e.ty(), target));
                }
                folded_cast_value(&e, target, env, || unsupported_coercion(e.ty(), target))?
            }
        };
        return Ok(r::Expr::literal_with(
            converted,
            target.clone(),
            *has_explicit_type,
        ));
    }
    let collation = e.value_collation();
    let collation = if collation.is_compatible_with(target) {
        collation
    } else {
        Default::default()
    };
    Ok(r::Expr::collated_cast(e, target.clone(), collation))
}

pub(crate) fn add_cast_or_convert_literal_with_collation(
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

fn decimal_of_float_literal(
    e: &r::Expr,
    value: f64,
    float_literal_id: r::FloatLiteralId,
    target: &Type,
    env: FoldEnv<'_>,
) -> Result<r::Value> {
    if let Some(text) = env.float_literal_text(float_literal_id) {
        return decimal_value(&text, target).ok_or_else(|| no_decimal_value(&text, target));
    }
    folded_cast_value(e, target, env, || {
        no_decimal_value(&crate::encoding::double::render(value), target)
    })
}

pub(crate) fn folded_cast_value(
    e: &r::Expr,
    target: &Type,
    env: FoldEnv<'_>,
    on_failure: impl FnOnce() -> Error,
) -> Result<r::Value> {
    fold_cast(e, target, env).map_err(|failure| match failure {
        CastFailure::NeedsZoneOffsets(zone) => cast_needs_zone_offsets(&zone, target),
        CastFailure::Invalid | CastFailure::InvalidFields(_) | CastFailure::Unfoldable => {
            on_failure()
        }
    })
}

fn unsupported_coercion(from: &Type, to: &Type) -> Error {
    Error::unsupported(format!("implicit coercion from {from} to {to}"))
}

fn cast_failure(at: Option<Span>, value: &r::Value, ty: &Type, target: &Type) -> Error {
    let literal = literal_debug_string(value, ty);
    let target = target.short_type_name();
    let message = format!("Could not cast literal {literal} to type {target}");
    Error::type_mismatch(at, message)
}

/// `error` with the value of `enum_type` that `name` was perhaps meant to be.
fn enum_literal_coercion_failure(name: &str, enum_type: &EnumType, mut error: Error) -> Error {
    // Every value is in upper case.
    if let Some(suggestion) = crate::analyzer::expr::suggestion::closest_name(
        &name.to_upper(),
        enum_type.values().iter().map(|(value, _)| *value),
    ) {
        let _ = write!(error.message_mut(), "; Did you mean '{suggestion}'?");
        if suggestion.eq_ignore_case(name) {
            let note = " (Note: ENUM values are case sensitive)";
            error.message_mut().push_str(note);
        }
    }
    error
}

fn no_decimal_value(text: &str, target: &Type) -> Error {
    Error::analysis(
        AnalysisKind::InvalidValue,
        format!("Invalid {target} value: {text}"),
    )
}
