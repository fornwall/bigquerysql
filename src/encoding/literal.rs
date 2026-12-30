//! SQL string and bytes literals and identifiers that read back as the given value.
//!
//! Strings escape `\n`, `\r`, `\t`, `\\` and the enclosing quote with a
//! backslash, write other ASCII control characters as `\xHH`, and keep
//! characters outside ASCII as themselves.

use std::fmt::Write as _;

pub use crate::lexer::keyword::{to_always_quoted_identifier_literal, to_identifier_literal};

fn push_hex_escape(out: &mut String, b: u8) {
    let _ = write!(out, "\\x{b:02x}");
}

/// `bytes` as Abseil's `CEscape` writes them, with an octal escape for each byte that is not
/// printable ASCII. BigQuery quotes a text that it cannot cast in this way.
pub fn c_escaped(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for b in bytes {
        let _ = match b {
            b' '..=b'~' | b'\n' | b'\r' | b'\t' => write!(out, "{}", b.escape_ascii()),
            _ => write!(out, "\\{b:03o}"),
        };
    }
    out
}

/// The first `most` bytes of a text as BigQuery's errors quote it, with `...` if there are more.
pub fn start_escaped(text: &str, most: usize) -> String {
    let text = text.as_bytes();
    let mut shown = c_escaped(&text[..text.len().min(most)]);
    if text.len() > most {
        shown.push_str("...");
    }
    shown
}

fn preferred_quote(content: &[u8]) -> u8 {
    if content.contains(&b'"') && !content.contains(&b'\'') {
        b'\''
    } else {
        b'"'
    }
}

pub(crate) fn escape(out: &mut String, s: &str, quote: Option<u8>) {
    out.reserve(s.len());
    let mut last_hex_escape = false;
    for c in s.chars() {
        let mut is_hex_escape = false;
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '\'' | '"' | '`' => {
                if quote.is_none_or(|q| char::from(q) == c) {
                    out.push('\\');
                }
                out.push(c);
            }
            _ => {
                let printable = ('\x20'..='\x7e').contains(&c);
                if c.is_ascii() && (!printable || (last_hex_escape && c.is_ascii_hexdigit())) {
                    push_hex_escape(out, c as u8);
                    is_hex_escape = true;
                } else {
                    out.push(c);
                }
            }
        }
        last_hex_escape = is_hex_escape;
    }
}

pub(crate) fn escape_backquoted(s: &str) -> String {
    let mut out = String::new();
    escape(&mut out, s, Some(b'`'));
    out
}

fn quoted(s: &str, quote: u8) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push(char::from(quote));
    escape(&mut out, s, Some(quote));
    out.push(char::from(quote));
    out
}

/// `s` as a quoted string literal: in double quotes, or in single quotes when
/// `s` contains a `"` but no `'`.
///
/// ```
/// use bigquerysql::encoding::literal::to_string_literal;
///
/// assert_eq!(to_string_literal("it's\n"), r#""it's\n""#);
/// assert_eq!(to_string_literal(r#"say "hi""#), r#"'say "hi"'"#);
/// ```
pub fn to_string_literal(s: &str) -> String {
    quoted(s, preferred_quote(s.as_bytes()))
}

pub(crate) fn to_single_quoted_string_literal(s: &str) -> String {
    quoted(s, b'\'')
}

/// `s` as a string literal in double quotes.
pub fn to_double_quoted_string_literal(s: &str) -> String {
    quoted(s, b'"')
}

/// Appends `bytes` escaped for the body of a bytes literal enclosed in
/// `quote`, or with all of `'`, `"` and `` ` `` escaped when `quote` is
/// `None`.
///
/// Every byte outside printable ASCII, newlines included, becomes `\xHH`.
pub fn escape_bytes(out: &mut String, bytes: &[u8], quote: Option<u8>) {
    out.reserve(bytes.len());
    for &c in bytes {
        if !(0x20..=0x7e).contains(&c) {
            push_hex_escape(out, c);
            continue;
        }
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\'' | b'"' | b'`' => {
                if quote.is_none_or(|q| q == c) {
                    out.push('\\');
                }
                out.push(char::from(c));
            }
            _ => out.push(char::from(c)),
        }
    }
}

/// `bytes` as a `b"..."` bytes literal, choosing the quote as
/// [`to_string_literal`] does.
pub fn to_bytes_literal(bytes: &[u8]) -> String {
    let quote = preferred_quote(bytes);
    let mut out = String::with_capacity(bytes.len() + 3);
    out.push('b');
    out.push(char::from(quote));
    escape_bytes(&mut out, bytes, Some(quote));
    out.push(char::from(quote));
    out
}

#[cfg(test)]
mod tests {
    use super::{
        c_escaped, escape, escape_backquoted, escape_bytes, start_escaped, to_bytes_literal,
        to_double_quoted_string_literal, to_string_literal,
    };

    // INFORMATION_SCHEMA.TABLE_OPTIONS writes a description this way (bigquerytest-503519,
    // 2026-08-19); the description had no hexadecimal digit after a control character.
    #[test]
    fn the_double_quoted_rendering_never_switches_quote_character() {
        assert_eq!(to_string_literal("a\"b"), "'a\"b'");
        for (value, literal) in [
            ("a\"b", r#""a\"b""#),
            (
                "A\rB\tC\nD\\E\"F'G\u{7}H\u{8}I\u{c}J\u{b}KéL中M🙂N\u{1}O\u{7f}P`Q",
                r#""A\rB\tC\nD\\E\"F'G\x07H\x08I\x0cJ\x0bKéL中M🙂N\x01O\x7fP`Q""#,
            ),
        ] {
            assert_eq!(to_double_quoted_string_literal(value), literal);
        }
    }

    #[test]
    fn a_hexadecimal_digit_after_a_hexadecimal_escape_is_escaped_too() {
        for (value, escaped) in [
            ("a`b'c\"d\\e\nf\rg\th é中", r#"a\`b'c"d\\e\nf\rg\th é中"#),
            ("\u{7}Aa", r"\x07\x41\x61"),
            ("\u{7}ga", r"\x07ga"),
            ("\u{7}\na", r"\x07\na"),
            ("\u{7}`a", r"\x07\`a"),
            ("\u{7}'a", r"\x07'a"),
            ("\u{7}éa", r"\x07éa"),
            ("\u{7}\u{1f}a", r"\x07\x1f\x61"),
        ] {
            assert_eq!(escape_backquoted(value), escaped);
        }
        assert_eq!(to_string_literal("abc'\"`def"), r#""abc'\"`def""#);
    }

    #[test]
    fn escaping_escapes_the_enclosing_quote_or_all_three() {
        for (value, quote, escaped) in [
            ("abc'\"`def", Some(b'\''), r#"abc\'"`def"#),
            ("abc'\"`def", Some(b'"'), r#"abc'\"`def"#),
            ("abc'\"`def", Some(b'`'), r#"abc'"\`def"#),
            ("abc'\"`def", None, r#"abc\'\"\`def"#),
            ("\\我\\:\\杨欢\\", None, r"\\我\\:\\杨欢\\"),
            ("크롬\u{8}\t\n\u{b}\u{c}\r", None, r"크롬\x08\t\n\x0b\x0c\r"),
        ] {
            let mut out = String::new();
            escape(&mut out, value, quote);
            assert_eq!(out, escaped);
        }
    }

    #[test]
    fn c_escaped_renders_every_class_absl_cescape_does() {
        #[rustfmt::skip]
        let cases = [
            (b'\n', "\\n"), (b'\r', "\\r"), (b'\t', "\\t"), (b'"', "\\\""), (b'\'', "\\'"), (b'\\', "\\\\"),
            (b' ', " "), (b'~', "~"), (b'A', "A"), (0x00, "\\000"), (0x07, "\\007"), (0x1f, "\\037"),
            (0x7f, "\\177"), (0xC3, "\\303"), (0xE2, "\\342"), (0xF0, "\\360"), (0xFF, "\\377"),
        ];
        for (byte, want) in cases {
            assert_eq!(c_escaped(&[byte]), want, "byte {byte:#04x}");
        }
    }

    #[test]
    fn the_start_of_a_text_ends_also_within_a_character() {
        for (text, want) in [("abc", "abc"), ("ab\n", "ab\\n"), ("abé", "ab\\303...")] {
            assert_eq!(start_escaped(text, 3), want);
        }
    }

    #[test]
    fn byte_escaping_has_no_c_escapes_and_no_hex_run_guard() {
        for (bytes, quote, expected) in [
            (b"a\nb\tc\\d".as_slice(), None, "a\\x0ab\\x09c\\\\d"),
            (b"a\x7fc".as_slice(), None, "a\\x7fc"),
            (b"'\"`".as_slice(), None, "\\'\\\"\\`"),
            (b"'\"`".as_slice(), Some(b'"'), "'\\\"`"),
        ] {
            let mut out = String::new();
            escape_bytes(&mut out, bytes, quote);
            assert_eq!(out, expected, "escaping {bytes:?} inside {quote:?}");
        }

        for (bytes, expected) in [
            (b"".as_slice(), "b\"\""),
            (b"a\"b".as_slice(), "b'a\"b'"),
            (b"a'b".as_slice(), "b\"a'b\""),
            (b"q'z\"w".as_slice(), "b\"q'z\\\"w\""),
            (b"\xff\x00".as_slice(), "b\"\\xff\\x00\""),
        ] {
            assert_eq!(to_bytes_literal(bytes), expected, "{bytes:?}");
        }
    }
}
