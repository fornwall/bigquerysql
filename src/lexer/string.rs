//! Decodes string and bytes literals and quoted identifiers into the bytes they denote,
//! with GoogleSQL's escape rules and error messages.

/// The `r` and `b` letters before a literal's opening quote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LiteralPrefix {
    pub raw: bool,
    pub bytes: bool,
}

impl LiteralPrefix {
    /// The prefix of the string or bytes literal `source` starts with, if it starts with one.
    pub(crate) fn of(source: &[u8]) -> Option<LiteralPrefix> {
        let mut prefix = LiteralPrefix::default();
        for byte in source {
            match byte {
                b'\'' | b'"' => return Some(prefix),
                b'r' | b'R' if !prefix.raw => prefix.raw = true,
                b'b' | b'B' if !prefix.bytes => prefix.bytes = true,
                _ => return None,
            }
        }
        None
    }

    pub(crate) fn len(self) -> usize {
        usize::from(self.raw) + usize::from(self.bytes)
    }

    pub(crate) fn noun(self) -> &'static str {
        match (self.raw, self.bytes) {
            (false, false) => "string literal",
            (true, false) => "raw string literal",
            (false, true) => "bytes literal",
            (true, true) => "raw bytes literal",
        }
    }
}

/// Why a literal fails to decode, and the byte offset into its text where the error
/// is reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodeError {
    pub offset: usize,
    pub message: String,
}

/// The bytes that `source`, a string or bytes literal or a quoted identifier, denotes.
pub(crate) fn literal_value(source: &str) -> Result<Vec<u8>, DecodeError> {
    let source = source.as_bytes();
    if source == b"``" {
        return Err(DecodeError {
            offset: 0,
            message: "Invalid empty identifier".to_owned(),
        });
    }
    let prefix = LiteralPrefix::of(source).unwrap_or_default();
    let quoted = &source[prefix.len()..];
    let quote_len = if matches!(quoted, [a, b, c, ..] if a == b && b == c) {
        3
    } else {
        1
    };
    decode(&quoted[quote_len..quoted.len() - quote_len], prefix).map_err(|mut error| {
        error.offset += prefix.len() + quote_len;
        error
    })
}

/// Decodes `content`, the text between the quotes, into the bytes the literal denotes.
pub(crate) fn decode(content: &[u8], prefix: LiteralPrefix) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::with_capacity(content.len());
    let mut at = 0;
    while let Some(plain) = content[at..]
        .iter()
        .position(|b| matches!(b, b'\\' | b'\r'))
    {
        out.extend_from_slice(&content[at..at + plain]);
        at += plain;
        if content[at] == b'\r' {
            out.push(b'\n');
            at += if content.get(at + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
            continue;
        }
        let error = |message: String| DecodeError {
            offset: at,
            message,
        };
        let escaped = *content
            .get(at + 1)
            .expect("a literal does not end in an unescaped backslash");
        if prefix.raw {
            out.extend_from_slice(&[b'\\', escaped]);
            at += 2;
            continue;
        }
        let numeric = |name, digits, radix| {
            numeric_escape(&content[at + 1..], name, digits, radix).map_err(error)
        };
        let (value, len) = match escaped {
            b'a' => (0x07, 1),
            b'b' => (0x08, 1),
            b'f' => (0x0C, 1),
            b'n' => (0x0A, 1),
            b'r' => (0x0D, 1),
            b't' => (0x09, 1),
            b'v' => (0x0B, 1),
            b'\\' | b'?' | b'\'' | b'"' | b'`' => (u32::from(escaped), 1),
            b'0'..=b'3' => numeric("Octal escape", 3, 8)?,
            b'x' | b'X' => numeric("Hex escape", 2, 16)?,
            b'u' | b'U' if prefix.bytes => {
                return Err(error(format!(
                    "Illegal escape sequence: Unicode escape sequence \\{} \
                     cannot be used in bytes literals",
                    char::from(escaped)
                )));
            }
            b'u' => numeric("\\u", 4, 16)?,
            b'U' => numeric("\\U", 8, 16)?,
            b'\n' | b'\r' => return Err(error("Illegal escaped newline".to_string())),
            _ => {
                let len = (escaped.leading_ones() as usize).max(1);
                return Err(error(format!(
                    "Illegal escape sequence: \\{}",
                    source_text(&content[at + 1..], len)
                )));
            }
        };
        if prefix.bytes {
            out.push(value as u8);
        } else if let Some(char) = char::from_u32(value) {
            out.extend_from_slice(char.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            return Err(error(format!(
                "Illegal escape sequence: Unicode value \\{} is invalid",
                source_text(&content[at + 1..], len)
            )));
        }
        at += 1 + len;
    }
    out.extend_from_slice(&content[at..]);
    Ok(out)
}

/// The value of the escape `source` starts with, after its backslash, and its length.
fn numeric_escape(
    source: &[u8],
    name: &str,
    digits: usize,
    radix: u32,
) -> Result<(u32, usize), String> {
    let (marker_len, radix_name) = if radix == 16 {
        (1, "hex")
    } else {
        (0, "octal")
    };
    let len = marker_len + digits;
    let malformed = || {
        format!(
            "Illegal escape sequence: {name} must be followed by {digits} {radix_name} digits \
             but saw: \\{}",
            source_text(source, len)
        )
    };
    let mut value = 0;
    for &byte in &source.get(..len).ok_or_else(malformed)?[marker_len..] {
        let digit = char::from(byte).to_digit(radix).ok_or_else(malformed)?;
        value = value * radix + digit;
        if value > 0x10FFFF {
            return Err(format!(
                "Illegal escape sequence: Value of \\{} exceeds Unicode limit (0x0010FFFF)",
                source_text(source, len)
            ));
        }
    }
    Ok((value, len))
}

fn source_text(source: &[u8], len: usize) -> String {
    String::from_utf8_lossy(&source[..len.min(source.len())]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, LiteralPrefix, decode, literal_value};

    const PLAIN: LiteralPrefix = LiteralPrefix {
        raw: false,
        bytes: false,
    };
    const RAW: LiteralPrefix = LiteralPrefix {
        raw: true,
        bytes: false,
    };
    const BYTES: LiteralPrefix = LiteralPrefix {
        raw: false,
        bytes: true,
    };
    const RAW_BYTES: LiteralPrefix = LiteralPrefix {
        raw: true,
        bytes: true,
    };

    fn err(content: &str, prefix: LiteralPrefix) -> DecodeError {
        decode(content.as_bytes(), prefix).unwrap_err()
    }

    #[test]
    fn each_prefix_decodes_the_escapes_it_accepts() {
        #[rustfmt::skip]
        let cases: &[(&str, LiteralPrefix, &[u8])] = &[
            (r"a\tb\n", PLAIN, b"a\tb\n"),
            (r"\x41\x42", PLAIN, b"AB"),
            (r"\101", PLAIN, b"A"),
            (r"A\U00000042", PLAIN, b"AB"),
            (r"\xff", PLAIN, "\u{ff}".as_bytes()),
            (r"\xff", BYTES, &[0xFF]),
            (r"a\nb", RAW, b"a\\nb"),
            (r"\q", RAW, b"\\q"),
        ];
        for &(content, prefix, want) in cases {
            assert_eq!(
                decode(content.as_bytes(), prefix).unwrap(),
                want,
                "{content:?} as {prefix:?}"
            );
        }
    }

    #[test]
    fn illegal_escape_messages_match_upstream() {
        #[rustfmt::skip]
        let cases: &[(&str, LiteralPrefix, &str)] = &[
            (r"\q", PLAIN, r"Illegal escape sequence: \q"),
            (r"\400", PLAIN, r"Illegal escape sequence: \4"),
            (r"\12", PLAIN, r"Illegal escape sequence: Octal escape must be followed by 3 octal digits but saw: \12"),
            (r"\37A", PLAIN, r"Illegal escape sequence: Octal escape must be followed by 3 octal digits but saw: \37A"),
            (r"\x4", PLAIN, r"Illegal escape sequence: Hex escape must be followed by 2 hex digits but saw: \x4"),
            (r"\xFG!", PLAIN, r"Illegal escape sequence: Hex escape must be followed by 2 hex digits but saw: \xFG"),
            (r"\u123", PLAIN, r"Illegal escape sequence: \u must be followed by 4 hex digits but saw: \u123"),
            (r"\u002G!", PLAIN, r"Illegal escape sequence: \u must be followed by 4 hex digits but saw: \u002G"),
            (r"\ude8c", PLAIN, r"Illegal escape sequence: Unicode value \ude8c is invalid"),
            (r"\U0000D83D", PLAIN, r"Illegal escape sequence: Unicode value \U0000D83D is invalid"),
            (r"\U12345678", PLAIN, r"Illegal escape sequence: Value of \U12345678 exceeds Unicode limit (0x0010FFFF)"),
            (r"\U00100G00", PLAIN, r"Illegal escape sequence: \U must be followed by 8 hex digits but saw: \U00100G00"),
            (r"\u0041", BYTES, "Illegal escape sequence: Unicode escape sequence \\u cannot be used in bytes literals"),
            (r"\U00000041", BYTES, "Illegal escape sequence: Unicode escape sequence \\U cannot be used in bytes literals"),
            ("\\\n", PLAIN, "Illegal escaped newline"),
        ];
        for &(content, prefix, message) in cases {
            assert_eq!(
                err(content, prefix).message,
                message,
                "{content:?} as {prefix:?}"
            );
        }
    }

    #[test]
    fn escape_errors_point_at_the_backslash() {
        for (content, offset) in [
            (r"ab\cA", 2),
            (r"abcd\e", 4),
            ("line1\\\nline2", 5),
            (r"\U12345678", 0),
        ] {
            assert_eq!(err(content, PLAIN).offset, offset, "{content:?}");
        }
    }

    #[test]
    fn decode_never_panics_on_bytes_without_an_unescaped_final_backslash() {
        fn walk(alphabet: &[u8], buf: &mut Vec<u8>, depth: usize) {
            if buf.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 0 {
                for prefix in [PLAIN, RAW, BYTES, RAW_BYTES] {
                    let _ = decode(buf, prefix);
                }
            }
            if depth == 0 {
                return;
            }
            for &b in alphabet {
                buf.push(b);
                walk(alphabet, buf, depth - 1);
                buf.pop();
            }
        }
        walk(b"\\xU037G\n\xc3\xa9", &mut Vec::new(), 5);
    }

    #[test]
    fn a_literal_value_leaves_out_the_prefix_and_quotes() {
        #[rustfmt::skip]
        let cases: &[(&str, &[u8])] = &[
            ("''", b""), ("'a'", b"a"), (r#""\"""#, b"\""), ("\"\"\"\"\"\"", b""), ("'''a'b'''", b"a'b"),
            (r"r'\n'", b"\\n"), (r"B'\xff'", b"\xff"), (r"bR'\n'", b"\\n"), (r"`a\`b`", b"a`b"),
        ];
        for &(source, want) in cases {
            assert_eq!(literal_value(source).unwrap(), want, "{source:?}");
        }
    }
}
