use crate::analyzer::expr::literal::{invalid_int_literal, parse_int_literal};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::types::{
    BIGNUMERIC_MAX_PRECISION, BIGNUMERIC_MAX_SCALE, NUMERIC_MAX_PRECISION, NUMERIC_MAX_SCALE,
    ParameterBound, Type, TypeParameters,
};

fn error(at: Span, message: impl Into<String>) -> Error {
    Error::feature_not_enabled(Some(at), message)
}

pub(super) fn resolve(list: &ast::TypeParameterList, ty: &Type) -> Result<TypeParameters> {
    let values = parameter_values(list)?;
    let at = list.span;
    let name = ty.short_type_name();
    let message = match ty {
        Type::String | Type::Bytes => return string_or_bytes_length(&name, &values, at),
        Type::Numeric | Type::BigNumeric => {
            return numeric_digits(&name, *ty == Type::BigNumeric, &values, at);
        }
        Type::Timestamp => return timestamp_precision(&name, &values, at),
        Type::Array(_) => format!(
            "{name} type cannot have type parameters by itself, it can only have type parameters \
             on its element type"
        ),
        Type::Struct(_) => format!(
            "{name} type cannot have type parameters by itself, it can only have type parameters \
             on its struct fields"
        ),
        Type::Enum(_)
        | Type::Proto(_)
        | Type::Range(_)
        | Type::GraphElement(_)
        | Type::GraphPath(_)
        | Type::Measure(_)
        | Type::DatePart
        | Type::NormalizeMode => format!("Type {name} does not support type parameters"),
        _ => format!("{name} does not support type parameters"),
    };
    Err(error(at, message))
}

/// The parameters' values, `None` for a literal that is not an integer.
fn parameter_values(list: &ast::TypeParameterList) -> Result<Vec<Option<ParameterBound>>> {
    list.parameters
        .iter()
        .map(|parameter| match parameter {
            ast::TypeParameter::Max(_) => Ok(Some(ParameterBound::MaxKeyword)),
            ast::TypeParameter::Literal(ast::Expr::IntLiteral { text, span }) => {
                match parse_int_literal(text, false) {
                    Some(value) => Ok(Some(ParameterBound::Written(value))),
                    None => Err(invalid_int_literal(text, false, *span)),
                }
            }
            ast::TypeParameter::Literal(_) => Ok(None),
        })
        .collect()
}

fn integer(value: Option<ParameterBound>) -> Option<i64> {
    match value {
        Some(ParameterBound::Written(value)) => Some(value),
        Some(ParameterBound::MaxKeyword) | None => None,
    }
}

fn only_parameter(
    name: &str,
    values: &[Option<ParameterBound>],
    at: Span,
) -> Result<Option<ParameterBound>> {
    match values {
        [only] => Ok(*only),
        _ => Err(error(
            at,
            format!(
                "{name} type can only have one parameter. Found {} parameters",
                values.len()
            ),
        )),
    }
}

fn string_or_bytes_length(
    name: &str,
    values: &[Option<ParameterBound>],
    at: Span,
) -> Result<TypeParameters> {
    match only_parameter(name, values, at)? {
        Some(ParameterBound::Written(..=0)) => {
            Err(error(at, format!("{name} length must be greater than 0")))
        }
        Some(length) => Ok(TypeParameters::StringLength(length)),
        None => Err(error(
            at,
            format!("{name} length parameter must be an integer or MAX keyword"),
        )),
    }
}

fn numeric_digits(
    name: &str,
    is_bignumeric: bool,
    values: &[Option<ParameterBound>],
    at: Span,
) -> Result<TypeParameters> {
    if values.len() > 2 {
        return Err(error(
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
        Some(scale) => {
            integer(*scale).ok_or_else(|| error(at, format!("{name} scale must be an integer")))?
        }
    };
    if scale < 0 || scale > max_scale {
        return Err(error(
            at,
            format!("In {name}(P, S), S must be between 0 and {max_scale}"),
        ));
    }
    let precision = values
        .first()
        .expect("the parser rejects an empty type parameter list, so there is a precision");
    match *precision {
        Some(ParameterBound::Written(precision))
            if precision < scale.max(1) || precision > max_precision + scale =>
        {
            Err(error(
                at,
                precision_range(name, values.len(), scale, max_precision),
            ))
        }
        Some(ParameterBound::MaxKeyword) if !is_bignumeric => {
            Err(error(at, format!("{name} precision must be an integer")))
        }
        Some(precision) => Ok(TypeParameters::NumericDigits { precision, scale }),
        None => {
            let or_max = if is_bignumeric { " or MAX keyword" } else { "" };
            Err(error(
                at,
                format!("{name} precision must be an integer{or_max}"),
            ))
        }
    }
}

fn precision_range(name: &str, parameters: usize, scale: i64, max_precision: i64) -> String {
    if parameters == 1 {
        return format!("In {name}(P), P must be between 1 and {max_precision}");
    }
    let low = if scale == 0 { 1 } else { scale };
    format!(
        "In {name}(P, {scale}), P must be between {low} and {}",
        max_precision + scale
    )
}

fn timestamp_precision(
    name: &str,
    values: &[Option<ParameterBound>],
    at: Span,
) -> Result<TypeParameters> {
    Err(error(
        at,
        match integer(only_parameter(name, values, at)?) {
            Some(0 | 3 | 6 | 9 | 12) => {
                "Timestamp precision type parameter is not supported".to_string()
            }
            _ => format!("{name} precision must be 0, 3, 6, 9, or 12"),
        },
    ))
}
