use super::*;
use crate::encoding::literal::to_string_literal;

const MAX_OUTPUT_WIDTH: u64 = 1024 * 1024;

/// Checks a literal pattern, and the number and types of the values it formats.
pub(super) fn check(call: &Arguments<'_>) -> Result<()> {
    let span = call.span;
    let [first, values @ ..] = call.args else {
        return Ok(());
    };
    let Some(r::Value::String(pattern)) = first.as_literal() else {
        return Ok(());
    };
    let limit = MAX_OUTPUT_WIDTH;
    if pattern.len() as u64 > limit {
        reject!(
            span,
            "Output string too long while evaluating FORMAT; limit {limit}"
        );
    }

    // The types each value may have, the one BigQuery names first; none for a value of any type.
    let mut expected: Vec<&[Type]> = Vec::new();
    let mut text = pattern.as_str();
    while let Some((_, after_percent)) = text.split_once('%') {
        let Some(conversion) = conversion(after_percent) else {
            let pattern = to_string_literal(pattern);
            reject!(span, "Invalid FORMAT string: {pattern}");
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
        if !matches!(width, "" | "*") && !width.parse::<u64>().is_ok_and(|width| width <= limit) {
            reject!(
                span,
                "Width {width} exceeds the maximum supported output width of FORMAT. Limit: {limit}"
            );
        }
        let types: &[Type] = match specifier {
            'd' | 'i' | 'o' | 'x' | 'X' => &[Type::Int64],
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' => &[Type::Float64, Type::Numeric, Type::BigNumeric],
            's' => &[Type::String],
            'p' | 'P' => &[Type::Json],
            't' | 'T' => &[],
            _ => {
                let found = to_string_literal(specifier.encode_utf8(&mut [0; 4]));
                let pattern = to_string_literal(pattern);
                reject!(
                    span,
                    "Invalid format specifier character {found} in FORMAT string: {pattern}"
                );
            }
        };
        let stars = usize::from(width == "*") + usize::from(precision == ".*");
        expected.extend(std::iter::repeat_n(&[Type::Int64][..], stars));
        expected.push(types);
    }

    let (wanted, got) = (expected.len() + 1, values.len() + 1);
    if wanted != got {
        let (few, pattern) = (
            if wanted > got { "few" } else { "many" },
            to_string_literal(pattern),
        );
        reject!(
            span,
            "Too {few} arguments to FORMAT for pattern {pattern}; Expected {wanted}; Got {got}"
        );
    }
    for (number, (value, types)) in (2..).zip(values.iter().zip(expected)) {
        if types.is_empty()
            && let Some(graph_value) = value.ty().find_graph_value()
        {
            let element = match graph_value {
                Type::GraphPath(path) => Type::GraphElement(path.node_type.clone()),
                element => element.clone(),
            };
            reject!(
                span,
                "Unsupported type for argument {number} to FORMAT: {element:#}"
            );
        }
        if let [named, ..] = types
            && let Some(got) = rejected_type(value.ty(), types)
        {
            return Err(mismatch!(
                span,
                "Invalid type for argument {number} to FORMAT; Expected {named:#}; Got {got:#}"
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

/// The conversion that starts `text`, after a percent sign, and the `rest` after it. Without a
/// character after the modifiers, the last of them is the specifier, as for BigQuery.
fn conversion(text: &str) -> Option<Conversion<'_>> {
    let (width, precision, after) = modifiers(text);
    let mut rest = after.chars();
    if let Some(specifier) = rest.next().filter(|specifier| *specifier != '\n') {
        let rest = rest.as_str();
        return Some(Conversion {
            width,
            precision,
            specifier,
            rest,
        });
    }
    let mut given_back = text[..text.len() - after.len()].chars();
    let specifier = given_back.next_back()?;
    let (width, precision, _) = modifiers(given_back.as_str());
    let rest = after;
    Some(Conversion {
        width,
        precision,
        specifier,
        rest,
    })
}

/// Skips the flags; returns the width, the precision with its period, and the text after them.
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

/// The type BigQuery names when `ty` is none of `types`: the first one inside, depth first.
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
