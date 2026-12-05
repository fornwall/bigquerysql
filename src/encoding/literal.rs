//! SQL string and bytes literals and identifiers that read back as the given value.
//!
//! Strings escape `\n`, `\r`, `\t`, `\\` and the enclosing quote with a
//! backslash, write other ASCII control characters as `\xHH`, and keep
//! characters outside ASCII as themselves.

pub use crate::lexer::keyword::{to_always_quoted_identifier_literal, to_identifier_literal};

fn push_hex_escape(out: &mut String, b: u8) {
    out.push_str("\\x");
    out.extend(super::hex::byte_digits(b).map(char::from));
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
        escape, escape_backquoted, escape_bytes, to_bytes_literal, to_double_quoted_string_literal,
        to_string_literal,
    };
    use crate::lexer::string::{StringLiteralFlavor, decode};

    fn escaped(s: &str, quote: Option<u8>) -> String {
        let mut out = String::new();
        escape(&mut out, s, quote);
        out
    }

    fn s(content: &str) -> String {
        String::from_utf8(decode(content.as_bytes(), StringLiteralFlavor::Plain).unwrap()).unwrap()
    }

    #[test]
    fn the_double_quoted_rendering_never_switches_quote_character() {
        assert_eq!(to_string_literal("a\"b"), "'a\"b'");
        assert_eq!(
            to_double_quoted_string_literal("a\"b"),
            "\"a\\\"b\"",
            "the two renderings differ in exactly one place, which quote character is chosen, \
             and both are BigQuery's: INFORMATION_SCHEMA.TABLE_OPTIONS reports a table \
             OPTIONS(description = 'has a \" double quote only') as the double-quoted literal \
             with an escaped quote rather than as the single-quoted form to_string_literal \
             picks (bigquerytest-503519, 2026-08-19)",
        );
        assert_eq!(to_double_quoted_string_literal("a'b"), "\"a'b\"");
        assert_eq!(to_double_quoted_string_literal("a`b"), "\"a`b\"");
        assert_eq!(to_double_quoted_string_literal(""), "\"\"");
        assert_eq!(
            to_double_quoted_string_literal(
                "A\rB\tC\nD\\E\"F'G\u{7}H\u{8}I\u{c}J\u{b}KéL中M🙂N\u{1}O\u{7f}P`Q"
            ),
            "\"A\\rB\\tC\\nD\\\\E\\\"F'G\\x07H\\x08I\\x0cJ\\x0bKéL中M🙂N\\x01O\\x7fP`Q\"",
            "the escaping is the shared one, measured through TABLE_OPTIONS over a description \
             carrying CR/LF/TAB, backslash and double quote escaped; single quote and backquote \
             left bare; BEL/BS/FF/VT and the other control characters as \\xHH rather than \
             \\a/\\b/\\f/\\v; non-ASCII as itself. One rule of `escape` this does not reach \
             is the hex-run rule, which re-escapes an ASCII hex digit that follows a \\xHH so \
             that \\x07a is written \\x07\\x61: the measured description put a non-hex-digit \
             after every control character, so on that shape alone the rendering is inherited \
             from `escape` rather than established through this view",
        );
    }

    #[test]
    fn escaping_follows_upstream_including_the_hex_run_rule() {
        assert_eq!(escape_backquoted("a`b"), "a\\`b");
        assert_eq!(escape_backquoted("a'b\"c"), "a'b\"c");
        assert_eq!(escape_backquoted("a\\b"), "a\\\\b");
        assert_eq!(escape_backquoted("a\nb\rc\td"), "a\\nb\\rc\\td");
        assert_eq!(escape_backquoted("é中"), "é中");
        assert_eq!(escape_backquoted("\u{7}"), "\\x07");
        assert_eq!(escape_backquoted("\u{1f}"), "\\x1f");
        assert_eq!(escape_backquoted("\u{7}a"), "\\x07\\x61");
        assert_eq!(escape_backquoted("\u{7}Aa"), "\\x07\\x41\\x61");
        assert_eq!(escape_backquoted("\u{7}g"), "\\x07g");
        assert_eq!(escape_backquoted("\u{7}ga"), "\\x07ga");
        assert_eq!(escape_backquoted("\u{7}\na"), "\\x07\\na");
        assert_eq!(escape_backquoted("\u{7}\ra"), "\\x07\\ra");
        assert_eq!(escape_backquoted("\u{7}\ta"), "\\x07\\ta");
        assert_eq!(escape_backquoted("\u{7}\\a"), "\\x07\\\\a");
        assert_eq!(escape_backquoted("\u{7}`a"), "\\x07\\`a");
        assert_eq!(escape_backquoted("\u{7}'a"), "\\x07'a");
        assert_eq!(escape_backquoted("\u{7}éa"), "\\x07éa");
        assert_eq!(escape_backquoted("\u{7}\u{8}a"), "\\x07\\x08\\x61");
        assert_eq!(escape_backquoted("\u{7}fF"), "\\x07\\x66\\x46");

        assert_eq!(to_string_literal(""), "\"\"");
        assert_eq!(to_string_literal("abc"), "\"abc\"");
        assert_eq!(to_string_literal("\u{7}"), "\"\\x07\"");
        assert_eq!(to_string_literal("abc'def"), "\"abc'def\"");
        assert_eq!(to_string_literal("abc\"def"), "'abc\"def'");
        assert_eq!(to_string_literal("abc`def"), "\"abc`def\"");
        assert_eq!(to_string_literal("abc'\"`def"), "\"abc'\\\"`def\"");
    }

    #[test]
    fn escaping_escapes_all_three_quotes_when_none_is_named() {
        assert_eq!(escaped("abc'\"`def", Some(b'\'')), "abc\\'\"`def");
        assert_eq!(escaped("abc'\"`def", Some(b'"')), "abc'\\\"`def");
        assert_eq!(escaped("abc'\"`def", Some(b'`')), "abc'\"\\`def");

        for (unescaped, expected) in [
            ("", ""),
            ("abc", "abc"),
            ("abc'def", "abc\\'def"),
            ("abc\"def", "abc\\\"def"),
            ("abc`def", "abc\\`def"),
            ("abc'\"`def", "abc\\'\\\"\\`def"),
            (" 你\t好,\r!\n", " 你\\t好,\\r!\\n"),
            ("試験' means \"test\"", "試験\\' means \\\"test\\\""),
            ("\\我\\:\\杨欢\\", "\\\\我\\\\:\\\\杨欢\\\\"),
            ("크롬\u{8}\t\n\u{b}\u{c}\r", "크롬\\x08\\t\\n\\x0b\\x0c\\r"),
        ] {
            assert_eq!(escaped(unescaped, None), expected, "escaping {unescaped:?}");
        }
    }

    #[test]
    fn escaping_round_trips_back_through_decode() {
        const VALUES: &[&str] = &[
            "",
            "abc",
            "abc123",
            "123abc",
            "_abc123",
            "_123",
            "abc def",
            "a`b",
            "a77b",
            "\"abc\"",
            "'abc'",
            "`abc`",
            "aaa'bbb\"ccc`ddd",
            "\n",
            "\\",
            "\\n",
            "\u{12}",
            "a,g  8q483 *(YG(*$(&*98fg\\r\\n\\t\u{12}gb",
            "a\u{0}c",
            "\u{1}1",
            "abc\u{b}Babc",
            "123\u{1}123",
            "\\\"谷歌\\\" is Google\\'s Chinese name",
        ];
        for &value in VALUES {
            assert_eq!(s(&escaped(value, None)), value, "EscapeString of {value:?}");
            assert_eq!(s(&escape_backquoted(value)), value, "backquoted {value:?}");
            let literal = to_string_literal(value);
            let quote = literal.chars().next().expect("a quoted literal");
            let content = literal
                .strip_prefix(quote)
                .and_then(|rest| rest.strip_suffix(quote))
                .expect("matching outer quotes");
            assert_eq!(s(content), value, "ToStringLiteral of {value:?}");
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
