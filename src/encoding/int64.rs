//! `INT64` values from text, as `CAST(... AS INT64)` reads them.

/// Parses `value` as `CAST(value AS INT64)` does: an optional sign, then
/// decimal digits or `0x`-prefixed hexadecimal digits, with ASCII whitespace
/// allowed around them.
///
/// # Errors
///
/// `value` without its leading spaces when it is not an integer in range.
pub fn parse(value: &str) -> Result<i64, &str> {
    let trimmed = value.trim_start_matches(' ');
    let base = if is_hex(trimmed.as_bytes()) { 16 } else { 10 };
    safe_strto64_base(trimmed, base).ok_or(trimmed)
}

pub(super) fn simple_atoi(s: &str) -> Option<i64> {
    safe_strto64_base(s, 10)
}

fn is_hex(s: &[u8]) -> bool {
    strip_hex_prefix(super::split_sign(s).1).is_some()
}

fn strip_hex_prefix(unsigned: &[u8]) -> Option<&[u8]> {
    match unsigned {
        [b'0', b'x' | b'X', digits @ ..] => Some(digits),
        _ => None,
    }
}

fn safe_strto64_base(s: &str, base: u32) -> Option<i64> {
    let (negative, unsigned) = super::split_sign(super::trim_ascii_space(s).as_bytes());
    let digits = match strip_hex_prefix(unsigned) {
        Some(digits) if base == 16 => digits,
        _ => unsigned,
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for &c in digits {
        let digit = i64::from(char::from(c).to_digit(base)?);
        value = value.checked_mul(i64::from(base))?;
        value = if negative {
            value.checked_sub(digit)?
        } else {
            value.checked_add(digit)?
        };
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::{parse, simple_atoi};

    const REFERENCE_GRAMMAR: &[(&str, Option<i64>, &str)] = &[
        ("12", Some(12), "plain decimal"),
        ("+3", Some(3), "one optional sign"),
        ("-3", Some(-3), "one optional sign"),
        (
            "010",
            Some(10),
            "no base-0 prefix logic: a leading zero is not octal",
        ),
        (
            " 3",
            Some(3),
            "TrimLeadingSpaces removes ASCII ' ' before anything else looks at the string",
        ),
        (
            "  12",
            Some(12),
            "the leading-space trim is a run, not one byte",
        ),
        (
            "12 ",
            Some(12),
            "safe_parse_sign_and_base trims absl::ascii_isspace from both ends",
        ),
        (" 12 ", Some(12), "both trims apply, in that order"),
        (
            "\t3",
            Some(3),
            "a tab is ascii_isspace even though it is not ' '",
        ),
        (
            "3\t",
            Some(3),
            "a tab is ascii_isspace even though it is not ' '",
        ),
        ("\n3", Some(3), "a newline is ascii_isspace"),
        ("\r3", Some(3), "a carriage return is ascii_isspace"),
        (
            "\u{b}3",
            Some(3),
            "\\v is absl::ascii_isspace but NOT Rust's u8::is_ascii_whitespace, and \
             CAST('\\v3' AS INT64) is 3 on the live service",
        ),
        ("\u{c}3", Some(3), "\\f is absl::ascii_isspace"),
        ("\u{a0}3", None, "non-ASCII whitespace is never whitespace"),
        ("3\u{a0}", None, "non-ASCII whitespace is never whitespace"),
        ("0x10", Some(16), "IsHex picks base 16"),
        ("0X10", Some(16), "IsHex takes either case"),
        ("+0x10", Some(16), "IsHex looks past one sign"),
        ("-0x10", Some(-16), "IsHex looks past one sign"),
        (
            " -0x10",
            Some(-16),
            "the leading-space trim runs before IsHex",
        ),
        ("-0X1f", Some(-31), "hex digits are case insensitive"),
        ("0xAb", Some(171), "hex digits are case insensitive"),
        (
            " 0x10 ",
            Some(16),
            "the space trim leaves 0x at the front for IsHex",
        ),
        (
            "0x10 ",
            Some(16),
            "a trailing space is the digit loop's trim",
        ),
        (
            "0x10\t",
            Some(16),
            "a trailing tab is the digit loop's trim",
        ),
        (" +0x1", Some(1), "sign and prefix survive the space trim"),
        (
            "\t0x10",
            None,
            "TrimLeadingSpaces trims ' ' only, so IsHex sees \\t0x10, says no, and \
             base 10 chokes on the x: the two whitespace rules are distinct",
        ),
        (
            "\n0x10",
            None,
            "same as \\t0x10: only ' ' is trimmed before IsHex",
        ),
        (
            "0x",
            None,
            "IsHex requires the two characters, the digit loop requires a digit",
        ),
        ("-0x", None, "no digits after the prefix"),
        ("0X", None, "no digits after the prefix"),
        ("0xag", None, "g is not a hex digit"),
        (
            "00x10",
            None,
            "IsHex reads position 0 and 1, so 00x is base 10",
        ),
        (
            "+ 0x10",
            None,
            "a space after the sign is not trimmed by either rule",
        ),
        (
            "- 0x10",
            None,
            "a space after the sign is not trimmed by either rule",
        ),
        (
            " + 12",
            None,
            "a space after the sign is not trimmed by either rule",
        ),
        (
            "- 3",
            None,
            "a space after the sign is not trimmed by either rule",
        ),
        ("0x 10", None, "the prefix must be followed by digits"),
        ("0xx10", None, "the prefix is consumed once"),
        ("0x1p1", None, "no hex-float exponent"),
        ("0x_1", None, "no underscores"),
        ("x10", None, "no bare hex"),
        ("0b101", None, "no binary spelling"),
        ("0o10", None, "no octal spelling"),
        ("1_0", None, "no underscores"),
        ("1.0", None, "no decimal point"),
        ("1.5", None, "no decimal point"),
        ("1e3", None, "no exponent"),
        (
            "3abc",
            None,
            "every remaining byte must be a digit of the base",
        ),
        ("inf", None, "no float words"),
        ("NaN", None, "no float words"),
        (
            "abc",
            None,
            "every remaining byte must be a digit of the base",
        ),
        ("--3", None, "one sign only"),
        ("+-3", None, "one sign only"),
        ("-", None, "a sign with no digits"),
        ("+", None, "a sign with no digits"),
        ("", None, "empty after the trims"),
        (" ", None, "empty after the trims"),
        ("  ", None, "empty after the trims"),
        ("   ", None, "empty after the trims"),
        ("0x10 0", None, "an interior space is not a trim"),
        ("1 2", None, "an interior space is not a trim"),
        ("٣", None, "non-ASCII digits are not digits"),
        ("０", None, "non-ASCII digits are not digits"),
        (
            "9223372036854775807",
            Some(i64::MAX),
            "the range is INT64's",
        ),
        ("9223372036854775808", None, "the range is INT64's"),
        (
            "-9223372036854775808",
            Some(i64::MIN),
            "the reference's loop splits positive from negative precisely so i64::MIN is \
             reachable without forming its unrepresentable positive",
        ),
        ("-9223372036854775809", None, "the range is INT64's"),
        (
            "0x7fffffffffffffff",
            Some(i64::MAX),
            "the range check is per digit in hex too",
        ),
        (
            "0x8000000000000000",
            None,
            "the range check is per digit in hex too",
        ),
        (
            "-0x8000000000000000",
            Some(i64::MIN),
            "i64::MIN is reachable in hex too",
        ),
        ("-0x8000000000000001", None, "the range is INT64's"),
        (
            "0xFFFFFFFFFFFFFFFF",
            None,
            "the accumulation is never done in u64",
        ),
        (
            "18446744073709551615",
            None,
            "the accumulation is never done in u64",
        ),
    ];

    #[test]
    fn parse_is_string_to_numeric_int64_over_the_reference_grammar() {
        for &(input, want, why) in REFERENCE_GRAMMAR {
            assert_eq!(
                parse(input).ok(),
                want,
                "CAST({input:?} AS INT64), which the live service answers over a \
                 non-constant column: {why}"
            );
        }
    }

    #[test]
    fn a_rejection_reports_the_leading_space_trimmed_image() {
        assert_eq!(
            parse(" abc"),
            Err("abc"),
            "TrimLeadingSpaces mutates the string_view FormatError then quotes, so \
             CAST(' abc' AS INT64) is `Bad int64 value: abc` on the live service"
        );
        assert_eq!(
            parse("\tx"),
            Err("\tx"),
            "only ' ' is trimmed before the message is built"
        );
    }

    #[test]
    fn simple_atoi_is_the_base_ten_half_and_reads_no_hex_prefix() {
        assert_eq!(
            simple_atoi("0x10"),
            None,
            "absl::SimpleAtoi is safe_strto64_base(v, 10); only StringToNumeric's \
             IsHex step ever selects base 16"
        );
        assert_eq!(simple_atoi(" 12 "), Some(12));
        assert_eq!(simple_atoi("\u{b}12"), Some(12));
        assert_eq!(simple_atoi("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(simple_atoi("9223372036854775808"), None);
        assert_eq!(simple_atoi("010"), Some(10));
        assert_eq!(simple_atoi(""), None);
    }
}
