//! Decodes the text between a literal's quotes, or a quoted identifier's backticks,
//! into the bytes it denotes, with GoogleSQL's escape rules and error messages.

/// Which of `'...'`, `r'...'`, `b'...'` and `rb'...'` a literal is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StringLiteralFlavor {
    Plain,
    Raw,
    Bytes,
    RawBytes,
}

impl StringLiteralFlavor {
    #[cfg(test)]
    pub(crate) const ALL: [StringLiteralFlavor; 4] = [
        StringLiteralFlavor::Plain,
        StringLiteralFlavor::Raw,
        StringLiteralFlavor::Bytes,
        StringLiteralFlavor::RawBytes,
    ];

    pub(crate) const fn prefix_len(self) -> usize {
        match self {
            StringLiteralFlavor::Plain => 0,
            StringLiteralFlavor::Raw | StringLiteralFlavor::Bytes => 1,
            StringLiteralFlavor::RawBytes => 2,
        }
    }

    pub(crate) const fn is_raw(self) -> bool {
        match self {
            StringLiteralFlavor::Raw | StringLiteralFlavor::RawBytes => true,
            StringLiteralFlavor::Plain | StringLiteralFlavor::Bytes => false,
        }
    }

    pub(crate) const fn is_bytes(self) -> bool {
        match self {
            StringLiteralFlavor::Bytes | StringLiteralFlavor::RawBytes => true,
            StringLiteralFlavor::Plain | StringLiteralFlavor::Raw => false,
        }
    }

    pub(crate) const fn noun(self) -> &'static str {
        match self {
            StringLiteralFlavor::Plain => "string literal",
            StringLiteralFlavor::Raw => "raw string literal",
            StringLiteralFlavor::Bytes => "bytes literal",
            StringLiteralFlavor::RawBytes => "raw bytes literal",
        }
    }

    const fn cannot_end_with_backslash(self) -> &'static str {
        match self {
            StringLiteralFlavor::Raw | StringLiteralFlavor::RawBytes => {
                "Raw literals cannot end with odd number of \\"
            }
            StringLiteralFlavor::Bytes => "Bytes literal cannot end with \\",
            StringLiteralFlavor::Plain => "String literal cannot end with \\",
        }
    }
}

/// Why a literal fails to decode, and the byte offset into its quoted text where the
/// error is reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodeError {
    pub offset: usize,
    pub message: String,
}

impl DecodeError {
    fn new(offset: usize, message: impl Into<String>) -> DecodeError {
        DecodeError {
            offset,
            message: message.into(),
        }
    }
}

/// Decodes `content`, the text between the quotes, into the bytes the literal denotes.
pub(crate) fn decode(content: &[u8], flavor: StringLiteralFlavor) -> Result<Vec<u8>, DecodeError> {
    let end = content.len();
    let mut out = Vec::with_capacity(end);
    let mut i = 0;
    while i < end {
        let b = content[i];
        if b != b'\\' {
            if b == b'\r' {
                out.push(b'\n');
                i += 1;
                if content.get(i) == Some(&b'\n') {
                    i += 1;
                }
            } else {
                out.push(b);
                i += 1;
            }
            continue;
        }

        let p = i + 1;
        if p >= end {
            return Err(DecodeError::new(end, flavor.cannot_end_with_backslash()));
        }
        let next = content[p];

        if flavor.is_raw() {
            out.push(b'\\');
            out.push(next);
            i += 2;
            continue;
        }

        match next {
            b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'\\' | b'?' | b'\'' | b'"' | b'`' => {
                out.push(match next {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0C,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0B,
                    itself => itself,
                });
                i += 2;
            }

            b'0'..=b'3' => {
                let value = OCTAL.read(content, i)?;
                i += OCTAL.len();
                push_escape_value(&mut out, value, flavor);
            }
            b'x' | b'X' => {
                let value = HEX.read(content, i)?;
                i += HEX.len();
                push_escape_value(&mut out, value, flavor);
            }

            b'u' | b'U' => {
                if flavor.is_bytes() {
                    return Err(DecodeError::new(
                        i,
                        format!(
                            "Illegal escape sequence: Unicode escape sequence \\{} \
                             cannot be used in bytes literals",
                            char::from(next)
                        ),
                    ));
                }
                let esc = if next == b'u' { &UNICODE_4 } else { &UNICODE_8 };
                let cp = esc.read(content, i)?;
                let Some(ch) = char::from_u32(cp) else {
                    return Err(DecodeError::new(
                        i,
                        format!(
                            "Illegal escape sequence: Unicode value \\{} is invalid",
                            source_text(content, p, esc.width)
                        ),
                    ));
                };
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                i += esc.len();
            }

            b'\n' | b'\r' => return Err(DecodeError::new(i, "Illegal escaped newline")),

            _ => {
                return Err(DecodeError::new(
                    i,
                    format!("Illegal escape sequence: \\{}", escaped_char(content, p)),
                ));
            }
        }
    }
    Ok(out)
}

fn push_escape_value(out: &mut Vec<u8>, value: u32, flavor: StringLiteralFlavor) {
    if flavor.is_bytes() {
        out.push(value as u8);
    } else {
        let mut buf = [0u8; 4];
        out.extend_from_slice(
            char::from_u32(value)
                .unwrap()
                .encode_utf8(&mut buf)
                .as_bytes(),
        );
    }
}

struct NumericEscape {
    message_stem: &'static str,
    width: usize,
    digits: usize,
    radix: u32,
    max: Option<u32>,
}

const OCTAL: NumericEscape = NumericEscape {
    message_stem: "Octal escape must be followed by 3 octal digits",
    width: 3,
    digits: 3,
    radix: 8,
    max: None,
};
const HEX: NumericEscape = NumericEscape {
    message_stem: "Hex escape must be followed by 2 hex digits",
    width: 3,
    digits: 2,
    radix: 16,
    max: None,
};
const UNICODE_4: NumericEscape = NumericEscape {
    message_stem: "\\u must be followed by 4 hex digits",
    width: 5,
    digits: 4,
    radix: 16,
    max: None,
};
const UNICODE_8: NumericEscape = NumericEscape {
    message_stem: "\\U must be followed by 8 hex digits",
    width: 9,
    digits: 8,
    radix: 16,
    max: Some(0x10FFFF),
};

impl NumericEscape {
    fn len(&self) -> usize {
        1 + self.width
    }

    fn read(&self, content: &[u8], backslash: usize) -> Result<u32, DecodeError> {
        let p = backslash + 1;
        let short = |len: usize| {
            DecodeError::new(
                backslash,
                format!(
                    "Illegal escape sequence: {} but saw: \\{}",
                    self.message_stem,
                    source_text(content, p, len)
                ),
            )
        };
        if p + self.width > content.len() {
            return Err(short(content.len() - p));
        }
        let first_digit = p + self.width - self.digits;
        let mut value = 0u32;
        for k in 0..self.digits {
            let Some(digit) = char::from(content[first_digit + k]).to_digit(self.radix) else {
                return Err(short(self.width));
            };
            value = value * self.radix + digit;
            if self.max.is_some_and(|max| value > max) {
                return Err(DecodeError::new(
                    backslash,
                    format!(
                        "Illegal escape sequence: Value of \\{} exceeds Unicode limit (0x0010FFFF)",
                        source_text(content, p, self.width)
                    ),
                ));
            }
        }
        Ok(value)
    }
}

fn source_text(content: &[u8], start: usize, len: usize) -> String {
    let start = start.min(content.len());
    let end = (start + len).min(content.len());
    String::from_utf8_lossy(&content[start..end]).into_owned()
}

fn escaped_char(content: &[u8], i: usize) -> String {
    let len = match content[i].leading_ones() {
        n @ 2..=4 => n as usize,
        _ => 1,
    };
    source_text(content, i, len)
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, StringLiteralFlavor as Flavor, decode};

    fn err(content: &str, flavor: Flavor) -> DecodeError {
        decode(content.as_bytes(), flavor).unwrap_err()
    }

    #[test]
    fn each_flavor_decodes_the_escapes_it_accepts() {
        #[rustfmt::skip]
        let cases: &[(&str, Flavor, &[u8])] = &[
            (r"a\tb\n", Flavor::Plain, b"a\tb\n"),
            (r"\x41\x42", Flavor::Plain, b"AB"),
            (r"\101", Flavor::Plain, b"A"),
            (r"A\U00000042", Flavor::Plain, b"AB"),
            (r"\xff", Flavor::Plain, "\u{ff}".as_bytes()),
            (r"\xff", Flavor::Bytes, &[0xFF]),
            (r"a\nb", Flavor::Raw, b"a\\nb"),
            (r"\q", Flavor::Raw, b"\\q"),
        ];
        for &(content, flavor, want) in cases {
            assert_eq!(
                decode(content.as_bytes(), flavor).unwrap(),
                want,
                "{content:?} as {flavor:?}"
            );
        }
    }

    #[test]
    fn illegal_escape_messages_match_upstream() {
        #[rustfmt::skip]
        let cases: &[(&str, Flavor, &str)] = &[
            (r"\q", Flavor::Plain, r"Illegal escape sequence: \q"),
            (r"\400", Flavor::Plain, r"Illegal escape sequence: \4"),
            (r"\12", Flavor::Plain, r"Illegal escape sequence: Octal escape must be followed by 3 octal digits but saw: \12"),
            (r"\37A", Flavor::Plain, r"Illegal escape sequence: Octal escape must be followed by 3 octal digits but saw: \37A"),
            (r"\x4", Flavor::Plain, r"Illegal escape sequence: Hex escape must be followed by 2 hex digits but saw: \x4"),
            (r"\xFG!", Flavor::Plain, r"Illegal escape sequence: Hex escape must be followed by 2 hex digits but saw: \xFG"),
            (r"\u123", Flavor::Plain, r"Illegal escape sequence: \u must be followed by 4 hex digits but saw: \u123"),
            (r"\u002G!", Flavor::Plain, r"Illegal escape sequence: \u must be followed by 4 hex digits but saw: \u002G"),
            (r"\ude8c", Flavor::Plain, r"Illegal escape sequence: Unicode value \ude8c is invalid"),
            (r"\U0000D83D", Flavor::Plain, r"Illegal escape sequence: Unicode value \U0000D83D is invalid"),
            (r"\U12345678", Flavor::Plain, r"Illegal escape sequence: Value of \U12345678 exceeds Unicode limit (0x0010FFFF)"),
            (r"\U00100G00", Flavor::Plain, r"Illegal escape sequence: \U must be followed by 8 hex digits but saw: \U00100G00"),
            (r"\u0041", Flavor::Bytes, "Illegal escape sequence: Unicode escape sequence \\u cannot be used in bytes literals"),
            (r"\U00000041", Flavor::Bytes, "Illegal escape sequence: Unicode escape sequence \\U cannot be used in bytes literals"),
            ("\\\n", Flavor::Plain, "Illegal escaped newline"),
            (r"abc\", Flavor::Plain, "String literal cannot end with \\"),
            (r"abc\", Flavor::Bytes, "Bytes literal cannot end with \\"),
            (r"abc\", Flavor::Raw, "Raw literals cannot end with odd number of \\"),
        ];
        for &(content, flavor, message) in cases {
            assert_eq!(
                err(content, flavor).message,
                message,
                "{content:?} as {flavor:?}"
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
            (r"abc\", 4),
        ] {
            assert_eq!(err(content, Flavor::Plain).offset, offset, "{content:?}");
        }
    }

    #[test]
    fn decode_never_panics_on_arbitrary_bytes() {
        fn walk(alphabet: &[u8], buf: &mut Vec<u8>, depth: usize) {
            for flavor in Flavor::ALL {
                let _ = decode(buf, flavor);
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
}
