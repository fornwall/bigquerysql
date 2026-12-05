//! The input normalization of `PARSE_NUMERIC` and `PARSE_BIGNUMERIC`.

use crate::ascii::is_space;

/// Rewrites `PARSE_NUMERIC` input into the plain form that
/// [`decimal::from_string`](super::decimal::from_string) reads: drops
/// whitespace and the commas in the integer part, and moves a trailing sign to
/// the front.
///
/// Returns `None` when `input` has characters `PARSE_NUMERIC` refuses
/// whatever their position. The result may still not be a number (`"."`
/// becomes `" ."`); the decimal parser decides that.
pub fn plain_form(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + 1);

    out.push(b' ');

    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'+' || byte == b'-' {
            out.push(byte);
        } else if !is_space(byte) {
            break;
        }
        index += 1;
    }

    let mut whole_part_empty = true;
    let mut has_digit = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_digit() {
            out.push(byte);
            has_digit = true;
        } else if byte != b',' {
            break;
        }
        whole_part_empty = false;
        index += 1;
    }
    if !whole_part_empty && !has_digit {
        return None;
    }

    if index < bytes.len() && bytes[index] == b'.' {
        out.push(b'.');
        index += 1;
    }
    copy_leading_digits(bytes, &mut index, &mut out);

    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        out.push(bytes[index]);
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            out.push(bytes[index]);
            index += 1;
        }
        copy_leading_digits(bytes, &mut index, &mut out);
    }

    skip_whitespace(bytes, &mut index);
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        out[0] = bytes[index];
        index += 1;
    }
    skip_whitespace(bytes, &mut index);

    if index < bytes.len() {
        return None;
    }
    Some(String::from_utf8(out).expect("every copied byte is ASCII"))
}

fn copy_leading_digits(bytes: &[u8], index: &mut usize, out: &mut Vec<u8>) {
    while *index < bytes.len() && bytes[*index].is_ascii_digit() {
        out.push(bytes[*index]);
        *index += 1;
    }
}

fn skip_whitespace(bytes: &[u8], index: &mut usize) {
    while *index < bytes.len() && is_space(bytes[*index]) {
        *index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::plain_form;

    #[test]
    fn rewrites_what_from_string_can_read_and_refuses_the_rest() {
        for (input, expected) in [
            ("1.5", Some(" 1.5")),
            ("-1.5", Some(" -1.5")),
            ("1.5-", Some("-1.5")),
            ("-1.5-", Some("--1.5")),
            ("-  1.5", Some(" -1.5")),
            (",,,5", Some(" 5")),
            ("1,23,4", Some(" 1234")),
            (",", None),
            (".", Some(" .")),
            ("1e", Some(" 1e")),
            ("", Some(" ")),
            ("\u{a0}1.5", None),
            ("1.5\u{a0}", None),
        ] {
            assert_eq!(
                plain_form(input).as_deref(),
                expected,
                "plain_form({input:?})"
            );
        }
    }
}
