use super::*;
use crate::encoding::literal::to_string_literal;

const MAX_OUTPUT_WIDTH: u64 = 1024 * 1024;

/// Checks a literal pattern, and the number and types of the values it formats.
pub(super) fn check(call: &Arguments<'_>) -> Result<()> {
    let span = call.span;
    let [first, values @ ..] = call.args else {
        return Ok(());
    };
    let r::Expr::Literal {
        value: r::Value::String(pattern),
        ..
    } = first
    else {
        return Ok(());
    };
    if pattern.len() as u64 > MAX_OUTPUT_WIDTH {
        reject!(
            span,
            "Output string too long while evaluating FORMAT; limit {MAX_OUTPUT_WIDTH}"
        );
    }

    // The types each value may have, the one BigQuery names first; none for a value of any type.
    let mut expected: Vec<&[Type]> = Vec::new();
    let mut text = pattern.as_str();
    while let Some((_, after_percent)) = text.split_once('%') {
        let Some(conversion) = conversion(after_percent) else {
            reject!(
                span,
                "Invalid FORMAT string: {}",
                to_string_literal(pattern)
            );
        };
        let Conversion {
            width,
            precision,
            specifier,
            rest,
        } = conversion;
        text = rest;
        // `%5%` and `%*%` are a percent sign as `%%` is, and take no value.
        if specifier == '%' {
            continue;
        }
        if !matches!(width, "" | "*")
            && !(width.parse::<u64>()).is_ok_and(|width| width <= MAX_OUTPUT_WIDTH)
        {
            reject!(
                span,
                "Width {width} exceeds the maximum supported output width of FORMAT. Limit: \
                 {MAX_OUTPUT_WIDTH}"
            );
        }
        let types: &[Type] = match specifier {
            'd' | 'i' | 'o' | 'x' | 'X' => &[Type::Int64],
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' => &[Type::Float64, Type::Numeric, Type::BigNumeric],
            's' => &[Type::String],
            'p' | 'P' => &[Type::Json],
            't' | 'T' => &[],
            _ => reject!(
                span,
                "Invalid format specifier character {} in FORMAT string: {}",
                to_string_literal(specifier.encode_utf8(&mut [0; 4])),
                to_string_literal(pattern)
            ),
        };
        if width == "*" {
            expected.push(&[Type::Int64]);
        }
        if precision == ".*" {
            expected.push(&[Type::Int64]);
        }
        expected.push(types);
    }

    if expected.len() != values.len() {
        reject!(
            span,
            "Too {} arguments to FORMAT for pattern {}; Expected {}; Got {}",
            if expected.len() > values.len() {
                "few"
            } else {
                "many"
            },
            to_string_literal(pattern),
            expected.len() + 1,
            values.len() + 1
        );
    }
    for (index, (value, types)) in values.iter().zip(expected).enumerate() {
        if types.is_empty()
            && let Some(graph_value) = value.ty().find_graph_value()
        {
            let element = match graph_value {
                Type::GraphPath(path) => Type::GraphElement(path.node_type.clone()),
                element => element.clone(),
            };
            reject!(
                span,
                "Unsupported type for argument {} to FORMAT: {}",
                index + 2,
                element.short_type_name()
            );
        }
        if let [named, ..] = types
            && let Some(got) = rejected_type(value.ty(), types)
        {
            return Err(Error::type_mismatch(
                span,
                format!(
                    "Invalid type for argument {} to FORMAT; Expected {}; Got {}",
                    index + 2,
                    named.short_type_name(),
                    got.short_type_name()
                ),
            ));
        }
    }
    Ok(())
}

/// Whether the valid `pattern` holds any text but its conversions of values.
pub(crate) fn has_text(pattern: &str) -> bool {
    let mut text = pattern;
    while let Some(conversion) = text.strip_prefix('%').and_then(conversion) {
        if conversion.specifier == '%' {
            return true;
        }
        text = conversion.rest;
    }
    !text.is_empty()
}

struct Conversion<'a> {
    width: &'a str,
    precision: &'a str,
    specifier: char,
    rest: &'a str,
}

/// The conversion that starts `text`, which follows a percent sign, and the `rest` after it.
/// Where no character follows the modifiers, the last of them is the specifier, as in the
/// regular expression BigQuery uses.
fn conversion(text: &str) -> Option<Conversion<'_>> {
    let (width, precision, after) = modifiers(text);
    let mut rest = after.chars();
    if let Some(specifier) = rest.next().filter(|specifier| *specifier != '\n') {
        return Some(Conversion {
            width,
            precision,
            specifier,
            rest: rest.as_str(),
        });
    }
    let mut given_back = text[..text.len() - after.len()].chars();
    let specifier = given_back.next_back()?;
    let (width, precision, _) = modifiers(given_back.as_str());
    Some(Conversion {
        width,
        precision,
        specifier,
        rest: after,
    })
}

/// Skips the flags that start `text`, and returns the width, the precision with its period, and
/// the text after them.
fn modifiers(text: &str) -> (&str, &str, &str) {
    let number = |text: &str| match text.as_bytes() {
        [b'*', ..] => 1,
        bytes => bytes
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count(),
    };
    let text = text.trim_start_matches(['-', '+', ' ', '#', '\'', '0']);
    let (width, text) = text.split_at(number(text));
    let precision = text.strip_prefix('.').map_or(0, |text| 1 + number(text));
    let (precision, rest) = text.split_at(precision);
    (width, precision, rest)
}

/// The type BigQuery names when `ty` is none of `types`: a composite names its first rejected
/// element, field or endpoint type, depth first, and itself when every one of those is accepted.
fn rejected_type<'a>(ty: &'a Type, types: &[Type]) -> Option<&'a Type> {
    match ty {
        Type::Array(inner) | Type::Range(inner) => Some(rejected_type(inner, types).unwrap_or(ty)),
        Type::Struct(fields) => {
            let mut fields = fields.iter();
            let rejected = fields.find_map(|field| rejected_type(&field.ty, types));
            Some(rejected.unwrap_or(ty))
        }
        _ => (!types.contains(ty)).then_some(ty),
    }
}
