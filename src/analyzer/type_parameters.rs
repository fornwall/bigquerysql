use crate::analyzer::expr::literal::{invalid_int_literal, parse_int_literal};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::types::{
    BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE, NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE,
    ParameterBound, Type, TypeParameters,
};

enum ParameterValue {
    Integer(i64),
    MaxKeyword,
    NotAnInteger,
}

impl ParameterValue {
    fn integer(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            Self::MaxKeyword | Self::NotAnInteger => None,
        }
    }
}

fn reject(at: Span, message: impl Into<String>) -> Error {
    Error::feature_not_enabled(Some(at), message)
}

pub(super) fn resolve(list: &ast::TypeParameterList, ty: &Type) -> Result<TypeParameters> {
    let values = parameter_values(list)?;
    let at = list.span;
    let name = ty.short_type_name();
    match ty {
        Type::String | Type::Bytes => string_or_bytes_length(&name, &values, at),
        Type::Numeric | Type::BigNumeric => {
            numeric_digits(&name, ty == &Type::BigNumeric, &values, at)
        }
        Type::Timestamp => timestamp_precision(&name, &values, at),
        Type::Array(_) => Err(reject(
            at,
            format!(
                "{name} type cannot have type parameters by itself, it can only have type \
                 parameters on its element type"
            ),
        )),
        Type::Struct(_) => Err(reject(
            at,
            format!(
                "{name} type cannot have type parameters by itself, it can only have type \
                 parameters on its struct fields"
            ),
        )),
        Type::Enum(_)
        | Type::Proto(_)
        | Type::Range(_)
        | Type::GraphElement(_)
        | Type::GraphPath(_)
        | Type::Measure(_)
        | Type::DatePart
        | Type::NormalizeMode => Err(reject(
            at,
            format!("Type {name} does not support type parameters"),
        )),
        Type::Int32
        | Type::Int64
        | Type::Uint32
        | Type::Uint64
        | Type::Bool
        | Type::Float32
        | Type::Float64
        | Type::Date
        | Type::Time
        | Type::Datetime
        | Type::Geography
        | Type::Json
        | Type::Interval
        | Type::Uuid => Err(reject(
            at,
            format!("{name} does not support type parameters"),
        )),
    }
}

fn parameter_values(list: &ast::TypeParameterList) -> Result<Vec<ParameterValue>> {
    list.parameters
        .iter()
        .map(|parameter| match parameter {
            ast::TypeParameter::Max(_) => Ok(ParameterValue::MaxKeyword),
            ast::TypeParameter::Literal(ast::Expr::IntLiteral { text, span }) => {
                parse_int_literal(text, false)
                    .map(ParameterValue::Integer)
                    .ok_or_else(|| invalid_int_literal(text, false, *span))
            }
            ast::TypeParameter::Literal(_) => Ok(ParameterValue::NotAnInteger),
        })
        .collect()
}

fn only_parameter<'a>(
    name: &str,
    values: &'a [ParameterValue],
    at: Span,
) -> Result<&'a ParameterValue> {
    let [only] = values else {
        return Err(reject(
            at,
            format!(
                "{name} type can only have one parameter. Found {} parameters",
                values.len()
            ),
        ));
    };
    Ok(only)
}

fn string_or_bytes_length(
    name: &str,
    values: &[ParameterValue],
    at: Span,
) -> Result<TypeParameters> {
    let only = only_parameter(name, values, at)?;
    match only {
        ParameterValue::Integer(length) if *length <= 0 => {
            Err(reject(at, format!("{name} length must be greater than 0")))
        }
        ParameterValue::Integer(length) => Ok(TypeParameters::StringLength(
            ParameterBound::Written(*length),
        )),
        ParameterValue::MaxKeyword => Ok(TypeParameters::StringLength(ParameterBound::MaxKeyword)),
        ParameterValue::NotAnInteger => Err(reject(
            at,
            format!("{name} length parameter must be an integer or MAX keyword"),
        )),
    }
}

fn numeric_digits(
    name: &str,
    is_bignumeric: bool,
    values: &[ParameterValue],
    at: Span,
) -> Result<TypeParameters> {
    if values.len() > 2 {
        return Err(reject(
            at,
            format!(
                "{name} type can only have 1 or 2 parameters. Found {} parameters",
                values.len()
            ),
        ));
    }
    let (max_precision, max_scale) = if is_bignumeric {
        (BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE)
    } else {
        (NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE)
    };
    let scale = match values.get(1) {
        None => 0,
        Some(written) => written
            .integer()
            .ok_or_else(|| reject(at, format!("{name} scale must be an integer")))?,
    };
    if scale < 0 || scale > max_scale {
        return Err(reject(
            at,
            format!("In {name}(P, S), S must be between 0 and {max_scale}"),
        ));
    }
    let precision = values
        .first()
        .expect("the parser rejects an empty type parameter list, so there is a precision");
    match precision {
        ParameterValue::Integer(precision) => {
            if *precision < scale.max(1) || *precision > max_precision + scale {
                return Err(reject(
                    at,
                    precision_range(name, values.len(), scale, max_precision),
                ));
            }
            Ok(TypeParameters::NumericDigits {
                precision: ParameterBound::Written(*precision),
                scale,
            })
        }
        ParameterValue::MaxKeyword if is_bignumeric => Ok(TypeParameters::NumericDigits {
            precision: ParameterBound::MaxKeyword,
            scale,
        }),
        ParameterValue::NotAnInteger if is_bignumeric => Err(reject(
            at,
            format!("{name} precision must be an integer or MAX keyword"),
        )),
        ParameterValue::MaxKeyword | ParameterValue::NotAnInteger => {
            Err(reject(at, format!("{name} precision must be an integer")))
        }
    }
}

fn precision_range(name: &str, written: usize, scale: i64, max_precision: i64) -> String {
    if written == 1 {
        return format!("In {name}(P), P must be between 1 and {max_precision}");
    }
    let low = if scale == 0 { 1 } else { scale };
    format!(
        "In {name}(P, {scale}), P must be between {low} and {}",
        max_precision + scale
    )
}

const TIMESTAMP_PRECISIONS: &str = "precision must be 0, 3, 6, 9, or 12";

fn timestamp_precision(name: &str, values: &[ParameterValue], at: Span) -> Result<TypeParameters> {
    let only = only_parameter(name, values, at)?;
    only.integer()
        .filter(|precision| (0..=12).contains(precision) && precision % 3 == 0)
        .ok_or_else(|| reject(at, format!("{name} {TIMESTAMP_PRECISIONS}")))?;
    Err(reject(at, TIMESTAMP_PRECISION_IS_OFF))
}

const TIMESTAMP_PRECISION_IS_OFF: &str = "Timestamp precision type parameter is not supported";
