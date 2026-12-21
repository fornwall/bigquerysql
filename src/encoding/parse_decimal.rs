//! The input normalization of `PARSE_NUMERIC` and `PARSE_BIGNUMERIC`.

use super::{take_char, take_digits};
use crate::ascii::is_space_char;

/// Rewrites `PARSE_NUMERIC` input into the plain form that
/// [`decimal::from_string`](super::decimal::from_string) reads: drops
/// whitespace and the commas in the integer part, and moves a trailing sign to
/// the front.
///
/// Returns `None` when `input` has characters `PARSE_NUMERIC` rejects
/// whatever their position. The result may still not be a number (`"."`
/// becomes `" ."`); the decimal parser decides that.
pub fn plain_form(input: &str) -> Option<String> {
    let is_sign = |c| matches!(c, '+' | '-');
    let mut rest = input.trim_start_matches(|c| is_sign(c) || is_space_char(c));
    let signs = &input[..input.len() - rest.len()];
    // The first character makes room for a trailing sign.
    let mut out = String::from(" ");
    out.extend(signs.chars().filter(|&c| is_sign(c)));

    let after_whole = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ',');
    let whole = &rest[..rest.len() - after_whole.len()];
    let digits = whole.replace(',', "");
    if digits.is_empty() && !whole.is_empty() {
        return None;
    }
    out.push_str(&digits);
    rest = after_whole;

    if take_char(&mut rest, ['.']).is_some() {
        out.push('.');
    }
    out.push_str(take_digits(&mut rest, usize::MAX));
    if let Some(exponent) = rest.strip_prefix(['e', 'E']) {
        out.push_str(&rest[..1]);
        rest = exponent;
        if let Some(sign) = rest.chars().next().filter(|&c| is_sign(c)) {
            out.push(sign);
            rest = &rest[1..];
        }
        out.push_str(take_digits(&mut rest, usize::MAX));
    }

    rest = rest.trim_start_matches(is_space_char);
    if rest.starts_with(is_sign) {
        out.replace_range(..1, &rest[..1]);
        rest = rest[1..].trim_start_matches(is_space_char);
    }
    rest.is_empty().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::plain_form;

    #[test]
    fn rewrites_what_from_string_can_read_and_rejects_the_rest() {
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
