use crate::encoding::literal::to_string_literal;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

const MAX_OUTPUT_WIDTH: u64 = 1024 * 1024;

pub(super) fn check(args: &[r::Expr], span: Span) -> Result<()> {
    let Some(r::Expr::Literal {
        value: r::Value::String(pattern),
        ..
    }) = args.first()
    else {
        return Ok(());
    };
    check_literal(pattern, &args[1..], span)
}

fn check_literal(pattern: &str, values: &[r::Expr], span: Span) -> Result<()> {
    if pattern.len() as u64 > MAX_OUTPUT_WIDTH {
        return invalid(
            span,
            format!("Output string too long while evaluating FORMAT; limit {MAX_OUTPUT_WIDTH}"),
        );
    }

    let mut cursor = 0;
    let mut next_arg = 0;
    let mut slots: Vec<(usize, Expected)> = Vec::new();

    while let Some(relative) = pattern[cursor..].find('%') {
        let Some(conversion) = consume(pattern, cursor + relative + 1) else {
            return invalid_format(pattern, span);
        };
        cursor = conversion.end;
        let Conversion {
            flags,
            width,
            precision,
            specifier,
            ..
        } = conversion;

        if specifier == '%' {
            if !(flags.is_empty() && width.is_empty() && precision.is_empty()) {
                return invalid_format(pattern, span);
            }
            continue;
        }

        if width != "*" && !width.is_empty() {
            check_width(width, span)?;
        }
        let expected = match specifier {
            'd' | 'i' | 'o' | 'x' | 'X' => Some(Expected::Int64),
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' => Some(Expected::Float),
            's' => Some(Expected::String),
            'p' | 'P' => Some(Expected::Json),
            't' | 'T' => None,
            _ => {
                return invalid(
                    span,
                    format!(
                        "Invalid format specifier character {} in FORMAT string: {}",
                        to_string_literal(specifier.encode_utf8(&mut [0; 4])),
                        to_string_literal(pattern)
                    ),
                );
            }
        };

        if width == "*" {
            slots.push((next_arg, Expected::Int64));
            next_arg += 1;
        }
        if precision == ".*" {
            slots.push((next_arg, Expected::Int64));
            next_arg += 1;
        }
        if let Some(expected) = expected {
            slots.push((next_arg, expected));
        }
        next_arg += 1;
    }

    if next_arg != values.len() {
        let direction = if next_arg > values.len() {
            "few"
        } else {
            "many"
        };
        return invalid(
            span,
            format!(
                "Too {direction} arguments to FORMAT for pattern {}; Expected {}; Got {}",
                to_string_literal(pattern),
                next_arg + 1,
                values.len() + 1
            ),
        );
    }

    for (index, expected) in slots {
        if let Some(value) = values.get(index) {
            check_present_type(value, index, expected, span)?;
        }
    }
    Ok(())
}

struct Conversion<'a> {
    flags: &'a str,
    width: &'a str,
    precision: &'a str,
    specifier: char,
    end: usize,
}

fn consume(pattern: &str, at: usize) -> Option<Conversion<'_>> {
    let (flags, width, precision, end) = greedy_prefix(pattern, at, pattern.len());
    if let Some(specifier) = pattern[end..].chars().next()
        && specifier != '\n'
    {
        return Some(Conversion {
            flags,
            width,
            precision,
            specifier,
            end: end + specifier.len_utf8(),
        });
    }
    if end == at {
        return None;
    }
    let specifier = char::from(pattern.as_bytes()[end - 1]);
    let (flags, width, precision, shortened) = greedy_prefix(pattern, at, end - 1);
    debug_assert_eq!(shortened, end - 1, "the give-back must stay decomposable");
    Some(Conversion {
        flags,
        width,
        precision,
        specifier,
        end,
    })
}

fn greedy_prefix(pattern: &str, at: usize, limit: usize) -> (&str, &str, &str, usize) {
    let bytes = pattern.as_bytes();
    let mut i = at;
    while i < limit && matches!(bytes[i], b'-' | b'+' | b' ' | b'#' | b'\'' | b'0') {
        i += 1;
    }
    let flags = &pattern[at..i];

    let width_start = i;
    if i < limit && bytes[i] == b'*' {
        i += 1;
    } else {
        while i < limit && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    let width = &pattern[width_start..i];

    let precision_start = i;
    if i < limit && bytes[i] == b'.' {
        i += 1;
        if i < limit && bytes[i] == b'*' {
            i += 1;
        } else {
            while i < limit && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    (flags, width, &pattern[precision_start..i], i)
}

#[derive(Clone, Copy)]
enum Expected {
    Int64,
    Float,
    String,
    Json,
}

impl Expected {
    fn name(self) -> &'static str {
        match self {
            Self::Int64 => "INT64",
            Self::Float => "FLOAT64",
            Self::String => "STRING",
            Self::Json => "JSON",
        }
    }

    fn accepts(self, ty: &Type) -> bool {
        match self {
            Self::Int64 => *ty == Type::Int64,
            Self::Float => matches!(
                ty,
                Type::Float32 | Type::Float64 | Type::Numeric | Type::BigNumeric
            ),
            Self::String => *ty == Type::String,
            Self::Json => *ty == Type::Json,
        }
    }
}

fn check_present_type(value: &r::Expr, index: usize, expected: Expected, span: Span) -> Result<()> {
    let Some(got) = rejected_type(value.ty(), expected) else {
        return Ok(());
    };
    Err(Error::type_mismatch(
        Some(span),
        format!(
            "Invalid type for argument {} to FORMAT; Expected {}; Got {}",
            index + 2,
            expected.name(),
            got.short_type_name()
        ),
    ))
}

/// The type BigQuery names when `ty` cannot be formatted as `expected`: a composite names its
/// first rejected element, field or endpoint type, depth first, and itself when every one of
/// those is accepted.
fn rejected_type(ty: &Type, expected: Expected) -> Option<&Type> {
    match ty {
        Type::Array(inner) | Type::Range(inner) => {
            Some(rejected_type(inner, expected).unwrap_or(ty))
        }
        Type::Struct(fields) => Some(
            fields
                .iter()
                .find_map(|field| rejected_type(&field.ty, expected))
                .unwrap_or(ty),
        ),
        _ => (!expected.accepts(ty)).then_some(ty),
    }
}

fn check_width(width: &str, span: Span) -> Result<()> {
    if width
        .parse::<i64>()
        .is_ok_and(|value| value <= MAX_OUTPUT_WIDTH as i64)
    {
        return Ok(());
    }
    invalid(
        span,
        format!(
            "Width {width} exceeds the maximum supported output width of FORMAT. Limit: \
             {MAX_OUTPUT_WIDTH}"
        ),
    )
}

fn invalid_format(pattern: &str, span: Span) -> Result<()> {
    invalid(
        span,
        format!("Invalid FORMAT string: {}", to_string_literal(pattern)),
    )
}

fn invalid(span: Span, message: String) -> Result<()> {
    Err(Error::invalid_clause_argument(Some(span), message))
}

#[cfg(test)]
mod tests {
    use super::{Conversion, consume};

    fn reference(pattern: &str, at: usize) -> Option<(String, String, String, char, usize)> {
        let bytes = pattern.as_bytes();
        let run = |from: usize, ok: fn(u8) -> bool| {
            let mut i = from;
            while i < bytes.len() && ok(bytes[i]) {
                i += 1;
            }
            i - from
        };
        let flag = |b: u8| matches!(b, b'-' | b'+' | b' ' | b'#' | b'\'' | b'0');
        let digit = |b: u8| b.is_ascii_digit();

        for flags_len in (0..=run(at, flag)).rev() {
            let i = at + flags_len;
            let mut widths: Vec<usize> = Vec::new();
            if bytes.get(i) == Some(&b'*') {
                widths.push(1);
            }
            widths.extend((0..=run(i, digit)).rev());
            for width_len in widths {
                let j = i + width_len;
                let mut precisions: Vec<usize> = Vec::new();
                if bytes.get(j) == Some(&b'.') {
                    if bytes.get(j + 1) == Some(&b'*') {
                        precisions.push(2);
                    }
                    precisions.extend((0..=run(j + 1, digit)).rev().map(|n| n + 1));
                }
                precisions.push(0);
                for precision_len in precisions {
                    let k = j + precision_len;
                    if let Some(specifier) = pattern[k..].chars().next()
                        && specifier != '\n'
                    {
                        return Some((
                            pattern[at..i].to_string(),
                            pattern[i..j].to_string(),
                            pattern[j..k].to_string(),
                            specifier,
                            k + specifier.len_utf8(),
                        ));
                    }
                }
            }
        }
        None
    }

    fn flatten(c: Option<Conversion<'_>>) -> Option<(String, String, String, char, usize)> {
        c.map(|c| {
            (
                c.flags.to_string(),
                c.width.to_string(),
                c.precision.to_string(),
                c.specifier,
                c.end,
            )
        })
    }

    #[test]
    fn the_linear_give_back_agrees_with_a_brute_force_backtracker() {
        const ALPHABET: &[char] = &['0', '-', '\'', '1', '*', '.', 'd', '%', '\n', 'é'];
        let mut image = String::new();
        fn walk(image: &mut String, depth: usize) {
            assert_eq!(
                flatten(consume(image, 0)),
                reference(image, 0),
                "consume({image:?})"
            );
            if depth == 0 {
                return;
            }
            for &c in ALPHABET {
                image.push(c);
                walk(image, depth - 1);
                image.pop();
            }
        }
        walk(&mut image, 6);
    }
}
