//! `INT64` values from text, as `CAST(... AS INT64)` reads them.

use super::{split_sign, strip_hex_prefix, trim_ascii_space};
use crate::ascii::is_space_char;

/// Parses `value` as `CAST(value AS INT64)` does: an optional sign, then
/// decimal digits or `0x`-prefixed hexadecimal digits, with ASCII whitespace
/// allowed around them.
///
/// # Errors
///
/// `value` without its leading spaces when it is not an integer in range.
pub fn parse(value: &str) -> Result<i64, &str> {
    let value = value.trim_start_matches(' ');
    let (negative, unsigned) = split_sign(value);
    match strip_hex_prefix(unsigned) {
        Some(digits) => parse_hexadecimal(negative, digits.trim_end_matches(is_space_char)),
        None => parse_base_10(value),
    }
    .ok_or(value)
}

pub(super) fn parse_base_10(text: &str) -> Option<i64> {
    trim_ascii_space(text).parse().ok()
}

fn parse_hexadecimal(negative: bool, digits: &str) -> Option<i64> {
    // `from_str_radix` would take a sign here.
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let magnitude = u64::from_str_radix(digits, 16).ok()?;
    if negative {
        0_i64.checked_sub_unsigned(magnitude)
    } else {
        magnitude.try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_base_10};

    #[test]
    fn parse_reads_what_a_cast_of_a_column_reads() {
        #[rustfmt::skip]
        let integers = [
            ("12", Some(12)), ("+3", Some(3)), ("-3", Some(-3)), ("010", Some(10)),
            (" 3", Some(3)), ("  12", Some(12)), ("12 ", Some(12)), (" 12 ", Some(12)),
            ("\t3", Some(3)), ("3\t", Some(3)), ("\n3", Some(3)), ("\r3", Some(3)),
            ("\u{b}3", Some(3)), ("\u{c}3", Some(3)), ("0x10", Some(16)), ("0X10", Some(16)),
            ("+0x10", Some(16)), ("-0x10", Some(-16)), (" -0x10", Some(-16)),
            ("-0X1f", Some(-31)), ("0xAb", Some(171)), (" 0x10 ", Some(16)), ("0x10 ", Some(16)),
            ("0x10\t", Some(16)), (" +0x1", Some(1)), ("9223372036854775807", Some(i64::MAX)),
            ("-9223372036854775808", Some(i64::MIN)), ("0x7fffffffffffffff", Some(i64::MAX)),
            ("-0x8000000000000000", Some(i64::MIN)),
        ];
        for (input, integer) in integers {
            assert_eq!(parse(input).ok(), integer, "{input:?}");
        }
        // Only spaces are trimmed before looking for `0x`, so a tab hides the prefix.
        #[rustfmt::skip]
        let rejected = [
            "\u{a0}3", "3\u{a0}", "\t0x10", "\n0x10", "0x", "-0x", "0X", "0xag", "00x10",
            "+ 0x10", "- 0x10", " + 12", "- 3", "0x 10", "0xx10", "0x1p1", "0x_1", "x10",
            "0b101", "0o10", "1_0", "1.0", "1.5", "1e3", "3abc", "inf", "NaN", "abc", "--3",
            "+-3", "-", "+", "", " ", "  ", "   ", "0x10 0", "1 2", "٣", "０",
            "9223372036854775808", "-9223372036854775809", "0x8000000000000000",
            "-0x8000000000000001", "0xFFFFFFFFFFFFFFFF", "18446744073709551615",
        ];
        for input in rejected {
            assert_eq!(parse(input).ok(), None, "{input:?}");
        }
    }

    #[test]
    fn an_error_quotes_the_input_without_its_leading_spaces() {
        assert_eq!(parse(" abc"), Err("abc"));
        assert_eq!(parse("\tx"), Err("\tx"));
    }

    #[test]
    fn parse_base_10_reads_no_hexadecimal_prefix() {
        for (input, integer) in [
            ("0x10", None),
            (" 12 ", Some(12)),
            ("\u{b}12", Some(12)),
            ("-9223372036854775808", Some(i64::MIN)),
            ("9223372036854775808", None),
            ("010", Some(10)),
            ("", None),
        ] {
            assert_eq!(parse_base_10(input), integer, "{input:?}");
        }
    }
}
