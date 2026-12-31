use super::*;
use crate::analyzer::expr::literal::int_literal;
use crate::types::TypeParameters;

#[derive(Clone, Copy)]
enum Parameter {
    Integer(i64),
    Max,
    Other,
}

pub(super) fn resolve(
    list: &ast::TypeParameterList,
    ty: &Type,
    src: &str,
) -> Result<TypeParameters> {
    let values = parameter_values(list, src)?;
    let at = list.span;
    let name = ty.short_type_name();
    if let Some(limits) = ty.decimal_limits() {
        return numeric_digits(&name, limits, *ty == Type::BigNumeric, &values, at);
    }
    let part = match ty {
        Type::String | Type::Bytes => return string_or_bytes_length(&name, &values, at),
        Type::Timestamp => return timestamp_precision(&name, &values, at),
        Type::Array(_) => "element type",
        Type::Struct(_) => "struct fields",
        Type::Enum(_)
        | Type::Range(_)
        | Type::GraphElement(_)
        | Type::GraphPath(_)
        | Type::Measure(_)
        | Type::DatePart => reject!(at, "Type {name} does not support type parameters"),
        _ => reject!(at, "{name} does not support type parameters"),
    };
    reject!(
        at,
        "{name} type cannot have type parameters by itself, it can only have type parameters on \
         its {part}"
    )
}

fn parameter_values(list: &ast::TypeParameterList, src: &str) -> Result<Vec<Parameter>> {
    list.iter()
        .map(|parameter| match parameter {
            ast::TypeParameter::Max { .. } => Ok(Parameter::Max),
            ast::TypeParameter::Literal(ast::Expr::IntLiteral { value, span }) => {
                int_literal(*value, span.text(src), false, *span).map(Parameter::Integer)
            }
            ast::TypeParameter::Literal(_) => Ok(Parameter::Other),
        })
        .collect()
}

fn only_parameter(name: &str, values: &[Parameter], at: Span) -> Result<Parameter> {
    let [only] = values else {
        let count = values.len();
        reject!(
            at,
            "{name} type can only have one parameter. Found {count} parameters"
        );
    };
    Ok(*only)
}

fn string_or_bytes_length(name: &str, values: &[Parameter], at: Span) -> Result<TypeParameters> {
    match only_parameter(name, values, at)? {
        Parameter::Integer(..=0) => Err(invalid!(at, "{name} length must be greater than 0")),
        Parameter::Integer(length) => Ok(TypeParameters::StringLength(length)),
        Parameter::Max => Ok(TypeParameters::MaxStringLength),
        Parameter::Other => {
            reject!(
                at,
                "{name} length parameter must be an integer or MAX keyword"
            )
        }
    }
}

fn numeric_digits(
    name: &str,
    (max_precision, max_scale): (i64, i64),
    takes_max: bool,
    values: &[Parameter],
    at: Span,
) -> Result<TypeParameters> {
    let count = values.len();
    if count > 2 {
        reject!(
            at,
            "{name} type can only have 1 or 2 parameters. Found {count} parameters"
        );
    }
    let scale = match values.get(1) {
        None => 0,
        Some(Parameter::Integer(scale)) => *scale,
        Some(Parameter::Max | Parameter::Other) => {
            reject!(at, "{name} scale must be an integer");
        }
    };
    if scale < 0 || scale > max_scale {
        reject!(at, "In {name}(P, S), S must be between 0 and {max_scale}");
    }
    let (low, high) = (scale.max(1), max_precision + scale);
    let precision = values.first();
    match *precision.expect("the parser rejects an empty type parameter list") {
        Parameter::Integer(precision) if !(low..=high).contains(&precision) => {
            let scale = if count == 1 {
                String::new()
            } else {
                format!(", {scale}")
            };
            reject!(
                at,
                "In {name}(P{scale}), P must be between {low} and {high}"
            )
        }
        Parameter::Integer(precision) => Ok(TypeParameters::NumericDigits { precision, scale }),
        Parameter::Max if takes_max => Ok(TypeParameters::MaxNumericDigits { scale }),
        Parameter::Max | Parameter::Other => {
            let or_max = if takes_max { " or MAX keyword" } else { "" };
            reject!(at, "{name} precision must be an integer{or_max}")
        }
    }
}

fn timestamp_precision(name: &str, values: &[Parameter], at: Span) -> Result<TypeParameters> {
    match only_parameter(name, values, at)? {
        Parameter::Integer(0 | 3 | 6 | 9 | 12) => {
            reject!(at, "Timestamp precision type parameter is not supported")
        }
        _ => reject!(at, "{name} precision must be 0, 3, 6, 9, or 12"),
    }
}
