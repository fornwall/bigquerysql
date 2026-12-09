//! `JSON` values: validating and normalizing JSON text as BigQuery stores it,
//! and writing JSON strings and numbers as BigQuery prints them.

use std::collections::BTreeMap;

enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

const EMPTY_INPUT: &str = "attempting to parse an empty input; check that your input string or \
                           stream contains the expected JSON";

/// What to do with a number that a `FLOAT64` cannot hold exactly, as
/// `PARSE_JSON`'s `wide_number_mode` argument selects.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum WideNumberMode {
    /// Store the nearest double.
    Round,
    /// Reject the document.
    Exact,
}

/// Validates the JSON document `text` and returns the compact form BigQuery
/// stores for it.
///
/// The result has no insignificant whitespace and object members sorted by
/// key, keeping the first of duplicate keys. Integers that fit `INT64` or
/// `UINT64` keep their digits; other numbers become the nearest double.
///
/// # Errors
///
/// BigQuery's message for malformed JSON or, under
/// [`WideNumberMode::Exact`], for a number a double cannot hold.
///
/// ```
/// use bigquerysql::encoding::json::{WideNumberMode, normalize};
///
/// let text = normalize(r#"{ "b": 1.50, "a": [true, null] }"#, WideNumberMode::Round);
/// assert_eq!(text.as_deref(), Ok(r#"{"a":[true,null],"b":1.5}"#));
/// ```
pub fn normalize(text: &str, wide_numbers: WideNumberMode) -> Result<String, String> {
    let value = document(text, wide_numbers, true)?;
    let mut out = String::with_capacity(text.len());
    value.write(&mut out);
    Ok(out)
}

pub(crate) fn object_fields(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut value = document(text, WideNumberMode::Round, false)?;
    let Json::Object(fields) = &mut value else {
        return Err("expected a JSON object".into());
    };
    Ok(std::mem::take(fields)
        .into_iter()
        .map(|(name, value)| {
            let mut encoded = String::new();
            value.write(&mut encoded);
            (name, encoded)
        })
        .collect())
}

fn document(
    text: &str,
    wide_numbers: WideNumberMode,
    keep_first_member: bool,
) -> Result<Json, String> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        at: usize::from(text.as_bytes().starts_with(b"\xef\xbb\xbf")) * 3,
        token_start: 0,
        current: Token::EndOfInput,
        wide_numbers,
        keep_first_member,
    };
    parser.current = parser.scan();
    parser.document()
}

enum Items<'a> {
    Array(std::slice::Iter<'a, Json>),
    Object(std::collections::btree_map::Iter<'a, String, Json>),
}

struct Level<'a> {
    items: Items<'a>,
    wrote_an_item: bool,
}

impl Json {
    fn write(&self, out: &mut String) {
        let mut open: Vec<Level<'_>> = Vec::new();
        let mut next = Some(self);
        loop {
            if let Some(value) = next.take() {
                match value {
                    Self::Null => out.push_str("null"),
                    Self::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
                    Self::Number(v) => out.push_str(v),
                    Self::String(v) => write_string(v, LineSeparators::Literal, out),
                    Self::Array(values) => {
                        out.push('[');
                        open.push(Level {
                            items: Items::Array(values.iter()),
                            wrote_an_item: false,
                        });
                    }
                    Self::Object(values) => {
                        out.push('{');
                        open.push(Level {
                            items: Items::Object(values.iter()),
                            wrote_an_item: false,
                        });
                    }
                }
            }
            let Some(level) = open.last_mut() else {
                return;
            };
            let (item, close) = match &mut level.items {
                Items::Array(values) => (values.next().map(|value| (None, value)), ']'),
                Items::Object(values) => (
                    values
                        .next()
                        .map(|(key, value)| (Some(key.as_str()), value)),
                    '}',
                ),
            };
            if let Some((key, value)) = item {
                if std::mem::replace(&mut level.wrote_an_item, true) {
                    out.push(',');
                }
                if let Some(key) = key {
                    write_string(key, LineSeparators::Literal, out);
                    out.push(':');
                }
                next = Some(value);
            } else {
                out.push(close);
                open.pop();
            }
        }
    }

    fn detach_children(&mut self, pending: &mut Vec<Json>) {
        match self {
            Self::Array(values) => pending.append(values),
            Self::Object(values) => pending.extend(std::mem::take(values).into_values()),
            Self::Null | Self::Bool(_) | Self::Number(_) | Self::String(_) => {}
        }
    }
}

impl Drop for Json {
    fn drop(&mut self) {
        let mut pending = Vec::new();
        self.detach_children(&mut pending);
        while let Some(mut value) = pending.pop() {
            value.detach_children(&mut pending);
        }
    }
}

/// How a JSON string writes U+2028 LINE SEPARATOR and U+2029 PARAGRAPH
/// SEPARATOR.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LineSeparators {
    /// As themselves, as in a stored `JSON` value.
    Literal,
    /// As `\u2028` and `\u2029`, as `TO_JSON_STRING` writes them.
    Escaped,
}

/// Appends `value` to `out` as a quoted JSON string, escaping `"`, `\` and
/// control characters (`\b`, `\t`, `\n`, `\f`, `\r`, otherwise `\u00XX`).
pub fn write_string(value: &str, line_separators: LineSeparators, out: &mut String) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' if line_separators == LineSeparators::Escaped => out.push_str("\\u2028"),
            '\u{2029}' if line_separators == LineSeparators::Escaped => out.push_str("\\u2029"),
            c if c < '\u{20}' => {
                out.push_str("\\u00");
                out.extend(super::hex::byte_digits(c as u8).map(char::from));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// [`write_string`] for bytes that need not be valid UTF-8; other bytes are
/// copied unchanged.
pub fn write_string_bytes(value: &[u8], line_separators: LineSeparators, out: &mut Vec<u8>) {
    out.push(b'"');
    let mut i = 0;
    while i < value.len() {
        let c = value[i];
        match c {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x00..=0x1f => {
                out.extend_from_slice(b"\\u00");
                out.extend_from_slice(&super::hex::byte_digits(c));
            }
            0xe2 if line_separators == LineSeparators::Escaped
                && value.get(i + 1) == Some(&0x80)
                && matches!(value.get(i + 2), Some(0xa8 | 0xa9)) =>
            {
                out.extend_from_slice(if value[i + 2] == 0xa8 {
                    b"\\u2028"
                } else {
                    b"\\u2029"
                });
                i += 3;
                continue;
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out.push(b'"');
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
    token_start: usize,
    current: Token,
    wide_numbers: WideNumberMode,
    keep_first_member: bool,
}

enum Frame {
    Array {
        values: Vec<Json>,
    },
    Object {
        values: BTreeMap<String, Json>,
        key: String,
    },
}

impl Frame {
    fn finish(self) -> Json {
        match self {
            Frame::Array { values } => Json::Array(values),
            Frame::Object { values, .. } => Json::Object(values),
        }
    }
}

enum Token {
    BeginArray,
    EndArray,
    BeginObject,
    EndObject,
    NameSeparator,
    ValueSeparator,
    Null,
    Bool(bool),
    Number(String),
    NumberOverflow(String),
    String(String),
    EndOfInput,
    Error(&'static str),
}

impl Parser<'_> {
    fn document(&mut self) -> Result<Json, String> {
        let value = self.value()?;
        match &self.current {
            Token::EndOfInput => Ok(value),
            _ => Err(self.syntax_error("value", Some("end of input"))),
        }
    }

    fn space(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn scan(&mut self) -> Token {
        self.space();
        match self.bytes.get(self.at).copied() {
            Some(b'[') => self.single(Token::BeginArray),
            Some(b']') => self.single(Token::EndArray),
            Some(b'{') => self.single(Token::BeginObject),
            Some(b'}') => self.single(Token::EndObject),
            Some(b':') => self.single(Token::NameSeparator),
            Some(b',') => self.single(Token::ValueSeparator),
            Some(b'n') => self.literal(b"null", Token::Null),
            Some(b't') => self.literal(b"true", Token::Bool(true)),
            Some(b'f') => self.literal(b"false", Token::Bool(false)),
            Some(b'"') => self.string(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'\0') | None => Token::EndOfInput,
            Some(_) => self.single(Token::Error("invalid literal")),
        }
    }

    fn single(&mut self, token: Token) -> Token {
        self.at += 1;
        token
    }

    fn advance(&mut self) {
        self.current = self.scan();
    }

    fn value(&mut self) -> Result<Json, String> {
        let mut open: Vec<Frame> = Vec::new();
        'value: loop {
            let mut done = match &mut self.current {
                Token::Null => {
                    self.advance();
                    Json::Null
                }
                Token::Bool(value) => {
                    let value = *value;
                    self.advance();
                    Json::Bool(value)
                }
                Token::Number(value) => {
                    let value = std::mem::take(value);
                    self.advance();
                    Json::Number(value)
                }
                Token::NumberOverflow(message) => return Err(std::mem::take(message)),
                Token::String(value) => {
                    let value = std::mem::take(value);
                    self.advance();
                    Json::String(value)
                }
                Token::BeginArray => {
                    self.advance();
                    if matches!(self.current, Token::EndArray) {
                        self.advance();
                        Json::Array(Vec::new())
                    } else {
                        open.push(Frame::Array { values: Vec::new() });
                        continue 'value;
                    }
                }
                Token::BeginObject => {
                    self.advance();
                    if matches!(self.current, Token::EndObject) {
                        self.advance();
                        Json::Object(BTreeMap::new())
                    } else {
                        let key = self.member_key()?;
                        open.push(Frame::Object {
                            values: BTreeMap::new(),
                            key,
                        });
                        continue 'value;
                    }
                }
                Token::Error(_) => return Err(self.syntax_error("value", None)),
                Token::EndOfInput if self.at == 0 => {
                    return Err(EMPTY_INPUT.to_string());
                }
                _ => return Err(self.syntax_error("value", Some("'[', '{', or a literal"))),
            };
            loop {
                let Some(frame) = open.last_mut() else {
                    return Ok(done);
                };
                match frame {
                    Frame::Array { values } => {
                        values.push(done);
                        match self.current {
                            Token::EndArray => self.advance(),
                            Token::ValueSeparator => {
                                self.advance();
                                continue 'value;
                            }
                            _ => return Err(self.syntax_error("array", Some("']'"))),
                        }
                    }
                    Frame::Object { values, key } => {
                        if self.keep_first_member {
                            values.entry(std::mem::take(key)).or_insert(done);
                        } else {
                            values.insert(std::mem::take(key), done);
                        }
                        match self.current {
                            Token::EndObject => self.advance(),
                            Token::ValueSeparator => {
                                self.advance();
                                *key = self.member_key()?;
                                continue 'value;
                            }
                            _ => return Err(self.syntax_error("object", Some("'}'"))),
                        }
                    }
                }
                done = open
                    .pop()
                    .expect("the frame just closed is still the innermost one")
                    .finish();
            }
        }
    }

    fn member_key(&mut self) -> Result<String, String> {
        let key = match &mut self.current {
            Token::String(key) => std::mem::take(key),
            _ => return Err(self.syntax_error("object key", Some("string literal"))),
        };
        self.advance();
        if !matches!(self.current, Token::NameSeparator) {
            return Err(self.syntax_error("object separator", Some("':'")));
        }
        self.advance();
        Ok(key)
    }

    fn literal(&mut self, word: &[u8], value: Token) -> Token {
        for &expected in word {
            match self.bytes.get(self.at) {
                Some(&actual) if actual == expected => self.at += 1,
                _ => {
                    if self.at < self.bytes.len() {
                        self.at += 1;
                    }
                    return Token::Error("invalid literal");
                }
            }
        }
        value
    }

    fn string(&mut self) -> Token {
        debug_assert_eq!(self.bytes.get(self.at), Some(&b'"'));
        self.token_start = self.at;
        self.at += 1;
        let mut out = String::new();
        let mut plain = self.at;
        loop {
            let Some(&byte) = self.bytes.get(self.at) else {
                return Token::Error("invalid string: missing closing quote");
            };
            match byte {
                b'"' => {
                    out.push_str(&self.text[plain..self.at]);
                    self.at += 1;
                    return Token::String(out);
                }
                b'\\' => {
                    out.push_str(&self.text[plain..self.at]);
                    self.at += 1;
                    if let Err(message) = escape_at(self.bytes, &mut self.at, &mut out) {
                        return Token::Error(message);
                    }
                    plain = self.at;
                }
                0x00..=0x1f => {
                    self.at += 1;
                    return Token::Error(control_character_error(byte));
                }
                b if b < 0x80 => self.at += 1,
                _ => {
                    let c = self.text[self.at..]
                        .chars()
                        .next()
                        .expect("input is UTF-8 and byte is present");
                    self.at += c.len_utf8();
                }
            }
        }
    }

    fn number(&mut self) -> Token {
        let start = self.at;
        self.token_start = start;
        if self.consume(b'-') && !matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
            self.consume_error_character();
            return Token::Error("invalid number; expected digit after '-'");
        }
        match self.bytes.get(self.at) {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                self.at += 1;
                while matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                    self.at += 1;
                }
            }
            _ => unreachable!("the number scanner is entered on '-' or a digit"),
        }
        let mut is_float = false;
        if self.consume(b'.') {
            is_float = true;
            if !matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                self.consume_error_character();
                return Token::Error("invalid number; expected digit after '.'");
            }
            while matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        if matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
            is_float = true;
            self.at += 1;
            if matches!(self.bytes.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
                if !matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                    self.consume_error_character();
                    return Token::Error("invalid number; expected digit after exponent sign");
                }
            } else if !matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                self.consume_error_character();
                return Token::Error("invalid number; expected '+', '-', or digit after exponent");
            }
            while matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        let image = &self.text[start..self.at];
        let as_double = |image: &str| {
            let mut rendered = String::new();
            write_double(parse_double(image)?, &mut rendered);
            match self.wide_numbers {
                WideNumberMode::Round => Ok(rendered),
                WideNumberMode::Exact => {
                    check_number_roundtrip(image, &rendered).map(|()| rendered)
                }
            }
        };
        let normalized = if !is_float {
            if let Ok(value) = image.parse::<u64>() {
                Ok(value.to_string())
            } else if let Ok(value) = image.parse::<i64>() {
                Ok(value.to_string())
            } else {
                as_double(image)
            }
        } else {
            as_double(image)
        };
        match normalized {
            Ok(normalized) => Token::Number(normalized),
            Err(message) => Token::NumberOverflow(message),
        }
    }

    fn consume(&mut self, byte: u8) -> bool {
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn consume_error_character(&mut self) {
        advance_over_error_character(self.bytes, &mut self.at);
    }

    fn syntax_error(&self, context: &str, expected: Option<&str>) -> String {
        let detail = match &self.current {
            Token::Error(message) => format!(
                "{message}; last read: '{}'",
                diagnostic_token(&self.text.as_bytes()[self.token_start..self.at])
            ),
            token => format!("unexpected {}", token.description()),
        };
        match expected {
            Some(expected) => {
                format!("syntax error while parsing {context} - {detail}; expected {expected}")
            }
            None => format!("syntax error while parsing {context} - {detail}"),
        }
    }
}

impl Token {
    fn description(&self) -> &'static str {
        match self {
            Self::BeginArray => "'['",
            Self::EndArray => "']'",
            Self::BeginObject => "'{'",
            Self::EndObject => "'}'",
            Self::NameSeparator => "':'",
            Self::ValueSeparator => "','",
            Self::Null => "null literal",
            Self::Bool(true) => "true literal",
            Self::Bool(false) => "false literal",
            Self::Number(_) => "number literal",
            Self::NumberOverflow(_) => "number literal",
            Self::String(_) => "string literal",
            Self::EndOfInput => "end of input",
            Self::Error(_) => unreachable!("errors have their own descriptions"),
        }
    }
}

fn diagnostic_token(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut plain = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte <= 0x1f {
            out.push_str(String::from_utf8_lossy(&bytes[plain..index]).as_ref());
            use std::fmt::Write;
            write!(out, "<U+{byte:04X}>").expect("writing to String cannot fail");
            plain = index + 1;
        }
    }
    out.push_str(String::from_utf8_lossy(&bytes[plain..]).as_ref());
    out
}

const BAD_ESCAPE: &str = "invalid string: forbidden character after backslash";
const BAD_HEX: &str = "invalid string: '\\u' must be followed by 4 hex digits";
const UNPAIRED_HIGH: &str =
    "invalid string: surrogate U+D800..U+DBFF must be followed by U+DC00..U+DFFF";
const UNPAIRED_LOW: &str = "invalid string: surrogate U+DC00..U+DFFF must follow U+D800..U+DBFF";

fn simple_escape(escape: u8) -> Option<char> {
    Some(match escape {
        b'"' => '"',
        b'\\' => '\\',
        b'/' => '/',
        b'b' => '\u{08}',
        b'f' => '\u{0c}',
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        _ => return None,
    })
}

fn advance_over_error_character(bytes: &[u8], at: &mut usize) {
    if *at < bytes.len() {
        *at += 1;
    }
}

fn scan_expected(bytes: &[u8], at: &mut usize, expected: u8) -> bool {
    let matches = bytes.get(*at) == Some(&expected);
    advance_over_error_character(bytes, at);
    matches
}

fn hex4(bytes: &[u8], at: &mut usize) -> Result<u16, &'static str> {
    let mut value = 0_u16;
    for _ in 0..4 {
        let Some(&c) = bytes.get(*at) else {
            return Err(BAD_HEX);
        };
        let Some(digit) = char::from(c).to_digit(16) else {
            advance_over_error_character(bytes, at);
            return Err(BAD_HEX);
        };
        *at += 1;
        value = value * 16 + digit as u16;
    }
    Ok(value)
}

fn unicode_escape(bytes: &[u8], at: &mut usize) -> Result<char, &'static str> {
    let high = hex4(bytes, at)?;
    let scalar = if (0xd800..=0xdbff).contains(&high) {
        if !scan_expected(bytes, at, b'\\') || !scan_expected(bytes, at, b'u') {
            return Err(UNPAIRED_HIGH);
        }
        let low = hex4(bytes, at)?;
        if !(0xdc00..=0xdfff).contains(&low) {
            return Err(UNPAIRED_HIGH);
        }
        0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(low) - 0xdc00)
    } else if (0xdc00..=0xdfff).contains(&high) {
        return Err(UNPAIRED_LOW);
    } else {
        u32::from(high)
    };
    Ok(char::from_u32(scalar).expect("validated JSON escape is a Unicode scalar"))
}

fn escape_at(bytes: &[u8], at: &mut usize, out: &mut String) -> Result<(), &'static str> {
    let Some(&escape) = bytes.get(*at) else {
        return Err(BAD_ESCAPE);
    };
    *at += 1;
    match simple_escape(escape) {
        Some(value) => out.push(value),
        None if escape == b'u' => out.push(unicode_escape(bytes, at)?),
        None => return Err(BAD_ESCAPE),
    }
    Ok(())
}

/// Decodes the JSON escapes in `text`, the contents of a JSON string without
/// its quotes, joining `\u` surrogate pairs; other characters are copied
/// unchanged.
///
/// # Errors
///
/// BigQuery's message for a malformed escape or an unpaired surrogate.
pub fn unescape_string(text: &str) -> Result<String, &'static str> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut plain = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        out.push_str(&text[plain..at]);
        at += 1;
        escape_at(bytes, &mut at, &mut out)?;
        plain = at;
    }
    out.push_str(&text[plain..]);
    Ok(out)
}

fn control_character_error(byte: u8) -> &'static str {
    const ERRORS: [&str; 32] = [
        "invalid string: control character U+0000 (NUL) must be escaped to \\u0000",
        "invalid string: control character U+0001 (SOH) must be escaped to \\u0001",
        "invalid string: control character U+0002 (STX) must be escaped to \\u0002",
        "invalid string: control character U+0003 (ETX) must be escaped to \\u0003",
        "invalid string: control character U+0004 (EOT) must be escaped to \\u0004",
        "invalid string: control character U+0005 (ENQ) must be escaped to \\u0005",
        "invalid string: control character U+0006 (ACK) must be escaped to \\u0006",
        "invalid string: control character U+0007 (BEL) must be escaped to \\u0007",
        "invalid string: control character U+0008 (BS) must be escaped to \\u0008 or \\b",
        "invalid string: control character U+0009 (HT) must be escaped to \\u0009 or \\t",
        "invalid string: control character U+000A (LF) must be escaped to \\u000A or \\n",
        "invalid string: control character U+000B (VT) must be escaped to \\u000B",
        "invalid string: control character U+000C (FF) must be escaped to \\u000C or \\f",
        "invalid string: control character U+000D (CR) must be escaped to \\u000D or \\r",
        "invalid string: control character U+000E (SO) must be escaped to \\u000E",
        "invalid string: control character U+000F (SI) must be escaped to \\u000F",
        "invalid string: control character U+0010 (DLE) must be escaped to \\u0010",
        "invalid string: control character U+0011 (DC1) must be escaped to \\u0011",
        "invalid string: control character U+0012 (DC2) must be escaped to \\u0012",
        "invalid string: control character U+0013 (DC3) must be escaped to \\u0013",
        "invalid string: control character U+0014 (DC4) must be escaped to \\u0014",
        "invalid string: control character U+0015 (NAK) must be escaped to \\u0015",
        "invalid string: control character U+0016 (SYN) must be escaped to \\u0016",
        "invalid string: control character U+0017 (ETB) must be escaped to \\u0017",
        "invalid string: control character U+0018 (CAN) must be escaped to \\u0018",
        "invalid string: control character U+0019 (EM) must be escaped to \\u0019",
        "invalid string: control character U+001A (SUB) must be escaped to \\u001A",
        "invalid string: control character U+001B (ESC) must be escaped to \\u001B",
        "invalid string: control character U+001C (FS) must be escaped to \\u001C",
        "invalid string: control character U+001D (GS) must be escaped to \\u001D",
        "invalid string: control character U+001E (RS) must be escaped to \\u001E",
        "invalid string: control character U+001F (US) must be escaped to \\u001F",
    ];
    ERRORS[usize::from(byte)]
}

const MAX_ROUNDTRIP_INPUT_LENGTH: usize = 1500;
const JSON_NUMBER_WORD_COUNT: u32 = 79;
const JSON_NUMBER_SCALE: i64 = 1074;
const DIGIT_TRIM_MODE_ERROR: u32 = 0;

fn check_number_roundtrip(written: &str, rendered: &str) -> Result<(), String> {
    if written.len() > MAX_ROUNDTRIP_INPUT_LENGTH {
        return Err(format!("Input number {written} is too long."));
    }
    if rendered == written {
        return Ok(());
    }
    let left = decimal_value(written).ok_or_else(|| failed_to_parse(written))?;
    let right = decimal_value(rendered).ok_or_else(|| failed_to_parse(rendered))?;
    if left == right {
        Ok(())
    } else {
        Err(format!(
            "Input number: {written} cannot round-trip through string representation"
        ))
    }
}

fn failed_to_parse(image: &str) -> String {
    format!(
        "Failed to parse {image} . word_count: {JSON_NUMBER_WORD_COUNT} scale: \
         {JSON_NUMBER_SCALE} trim_mode:{DIGIT_TRIM_MODE_ERROR}"
    )
}

fn decimal_value(image: &str) -> Option<(bool, Vec<u8>, i64)> {
    let (mantissa, exponent) = match image.split_once(['e', 'E']) {
        Some((mantissa, written)) => (mantissa, written.parse::<i64>().ok()?),
        None => (image, 0),
    };
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let leading_zeros = digits.iter().take_while(|&&d| d == b'0').count();
    digits.drain(..leading_zeros);
    while digits.last() == Some(&b'0') {
        digits.pop();
    }
    if digits.is_empty() {
        return Some((negative, digits, 0));
    }
    let place = exponent
        .checked_add(whole.len() as i64)?
        .checked_sub(leading_zeros as i64)?
        .checked_sub(digits.len() as i64)?;
    if place < -JSON_NUMBER_SCALE {
        return None;
    }
    Some((negative, digits, place))
}

fn parse_double(image: &str) -> Result<f64, String> {
    image
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("number overflow parsing '{image}'"))
}

/// Appends a finite double as a JSON number, as BigQuery prints a `JSON`
/// value's doubles: up to 17 significant digits, a `.0` on integral values,
/// and exponent form outside `1e-4` to `1e15`.
pub fn write_double(value: f64, out: &mut String) {
    if value.is_sign_negative() {
        out.push('-');
    }
    if value == 0.0 {
        out.push_str("0.0");
        return;
    }
    let mut buffer = [0; super::json_dtoa::DIGIT_CAPACITY];
    let (length, k) = super::json_dtoa::grisu2(value.abs(), &mut buffer);
    let mut digits = &buffer[..length];
    let mut point = length as isize + k;
    while digits.len() > 1 && digits[0] == b'0' {
        digits = &digits[1..];
        point -= 1;
    }
    while digits.len() > 1 && digits[digits.len() - 1] == b'0' {
        digits = &digits[..digits.len() - 1];
    }
    let digits = std::str::from_utf8(digits).expect("Grisu2 writes ASCII digits");
    let count = digits.len() as isize;
    if count <= point && point <= 15 {
        out.push_str(digits);
        out.extend(std::iter::repeat_n('0', (point - count) as usize));
        out.push_str(".0");
    } else if 0 < point && point <= 15 {
        let (whole, fraction) = digits.split_at(point as usize);
        out.push_str(whole);
        out.push('.');
        out.push_str(fraction);
    } else if -4 < point && point <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', point.unsigned_abs()));
        out.push_str(digits);
    } else {
        let (first, rest) = digits.split_at(1);
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        let exponent = point - 1;
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        use std::fmt::Write;
        write!(out, "{:02}", exponent.unsigned_abs()).expect("writing to String cannot fail");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_writers_agree_and_round_trip_controls_and_unicode() {
        let value: String = (0..=127)
            .map(char::from)
            .chain("é中🙂\u{2028}\u{2029}".chars())
            .collect();
        for mode in [LineSeparators::Literal, LineSeparators::Escaped] {
            let mut text = String::from("prefix");
            let mut bytes = b"prefix".to_vec();
            write_string(&value, mode, &mut text);
            write_string_bytes(value.as_bytes(), mode, &mut bytes);
            assert_eq!(bytes, text.as_bytes(), "{mode:?}");
            let parsed = document(&text[6..], WideNumberMode::Round, true).unwrap();
            let Json::String(decoded) = &parsed else {
                panic!("a quoted value parses as a string");
            };
            assert_eq!(decoded, &value, "{mode:?}");
            assert_eq!(
                text.contains("\\u2028\\u2029"),
                mode == LineSeparators::Escaped
            );
        }
    }

    #[test]
    fn object_fields_keep_last_duplicate_and_normalize_nested_values() {
        assert_eq!(
            object_fields(r#"{"z":0,"a":{"b":2,"a":1},"z":[true,"é"]}"#).unwrap(),
            [
                ("a".to_string(), r#"{"a":1,"b":2}"#.to_string()),
                ("z".to_string(), r#"[true,"é"]"#.to_string()),
            ]
        );
        assert_eq!(object_fields("[]").unwrap_err(), "expected a JSON object");
    }

    #[test]
    fn normalization_matches_json_value_dump() {
        #[rustfmt::skip]
        let cases = [
            ("true", "true"),
            ("null", "null"),
            ("\u{feff}1", "1"),
            (r#""v""#, r#""v""#),
            ("[1, 2, 3]", "[1,2,3]"),
            (r#"{"b":1,"a":2,"nested":{"z":0,"y":1},"a":9}"#, r#"{"a":2,"b":1,"nested":{"y":1,"z":0}}"#),
            (r#"{"k\u000a1":"\u263a\/"}"#, "{\"k\\n1\":\"☺/\"}"),
            ("-0", "0"),
            ("-0.0", "-0.0"),
            ("1e0", "1.0"),
            ("1e-6", "1e-06"),
            ("1e20", "1e+20"),
            ("1e23", "9.999999999999999e+22"),
            ("-1.6602278812080957e-145", "-1.6602278812080957e-145"),
            ("4226.6123648030525", "4226.6123648030525"),
            ("4.5960171494881736e25", "4.5960171494881736e+25"),
            ("1.7976931348623157e308", "1.7976931348623157e+308"),
            ("5e-324", "5e-324"),
            ("18446744073709551615", "18446744073709551615"),
        ];
        for (input, want) in cases {
            assert_eq!(
                normalize(input, WideNumberMode::Round).as_deref(),
                Ok(want),
                "{input}"
            );
        }
    }

    #[test]
    fn malformed_documents_are_rejected_usefully() {
        let note = format!(
            "nlohmann reaches for {EMPTY_INPUT:?} only where the end-of-input token is the first \
             character it read (`chars_read_total == 1`, json.hpp's `sax_parse_internal`), which \
             a NUL at offset zero is and a NUL behind a BOM, a space or an open bracket is not. \
             Each NUL and BOM row was asked of `googlesql-frontend` on 2026-08-04, spelling the \
             NUL `\\x00` inside the SQL literal, and answered with exactly this sentence."
        );
        #[rustfmt::skip]
        let whole = [
            ("", EMPTY_INPUT),
            ("\0", EMPTY_INPUT),
            ("\0abc", EMPTY_INPUT),
            ("\0\0", EMPTY_INPUT),
            ("\0 ", EMPTY_INPUT),
            ("1e99999", "number overflow parsing '1e99999'"),
        ];
        for (input, message) in whole {
            let got = normalize(input, WideNumberMode::Round).unwrap_err();
            assert_eq!(got, message, "{input:?}: {note}");
        }
        #[rustfmt::skip]
        let syntax_errors = [
            ("t", "value - invalid literal; last read: 't'"),
            ("+", "value - invalid literal; last read: '+'"),
            ("{", "object key - unexpected end of input; expected string literal"),
            ("[[[", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("[1, a]", "value - invalid literal; last read: '1, a'"),
            ("[tru]", "value - invalid literal; last read: '[tru]'"),
            ("é", "value - invalid literal; last read: '�'"),
            ("[é]", "value - invalid literal; last read: '[�'"),
            ("{é:1}", "object key - invalid literal; last read: '{�'; expected string literal"),
            (r#"{"a":}"#, "value - unexpected '}'; expected '[', '{', or a literal"),
            (r#""\q""#, "value - invalid string: forbidden character after backslash; last read: '\"\\q'"),
            (
                r#""\u12x4""#,
                "value - invalid string: '\\u' must be followed by 4 hex digits; last read: \
                 '\"\\u12x'",
            ),
            ("{a: b}", "object key - invalid literal; last read: '{a'; expected string literal"),
            (r#"{"a":tru}"#, "value - invalid literal; last read: '\"a\":tru}'"),
            (r#"{"a":[tru]}"#, "value - invalid literal; last read: '\"a\":[tru]'"),
            (r#"{"a" tru}"#, "object separator - invalid literal; last read: '\"a\" tru}'; expected ':'"),
            (r#"{"a":1, tru}"#, "object key - invalid literal; last read: '1, tru}'; expected string literal"),
            ("-]", "value - invalid number; expected digit after '-'; last read: '-]'"),
            ("1.", "value - invalid number; expected digit after '.'; last read: '1.'"),
            ("1e", "value - invalid number; expected '+', '-', or digit after exponent; last read: '1e'"),
            ("1e+", "value - invalid number; expected digit after exponent sign; last read: '1e+'"),
            ("[1 1e99999]", "array - unexpected number literal; expected ']'"),
            ("false true", "value - unexpected true literal; expected end of input"),
            ("1 2", "value - unexpected number literal; expected end of input"),
            ("[1,]", "value - unexpected ']'; expected '[', '{', or a literal"),
            (r#"{"a":1,}"#, "object key - unexpected '}'; expected string literal"),
            (r#""abc"#, "value - invalid string: missing closing quote; last read: '\"abc'"),
            (
                "\"\n\"",
                "value - invalid string: control character U+000A (LF) must be escaped to \\u000A \
                 or \\n; last read: '\"<U+000A>'",
            ),
            (" \0", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("\u{feff}\0", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("\u{feff}", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("[\0", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("{\0", "object key - unexpected end of input; expected string literal"),
            ("{\"a\":\0", "value - unexpected end of input; expected '[', '{', or a literal"),
            ("[1,\0", "value - unexpected end of input; expected '[', '{', or a literal"),
        ];
        for (input, tail) in syntax_errors {
            let got = normalize(input, WideNumberMode::Round).unwrap_err();
            assert_eq!(
                got,
                format!("syntax error while parsing {tail}"),
                "{input:?}: {note}"
            );
        }
    }

    const DEEP_NESTING_CHILD: &str = "BIGQUERYSQL_JSON_DEEP_NESTING";

    const DEEP_NESTING: usize = 85_000;

    const DEEP_NESTING_STACK_BYTES: usize = 1 << 20;

    const DEEP_NESTING_NORMALIZED: &str = "normalized both deep JSON documents, nested ";

    const DEEP_NESTING_TEST: &str = "a_json_document_nested_past_every_stack_normalizes_and_drops";

    fn normalized_length_off_a_small_stack(text: String) -> Result<usize, String> {
        std::thread::Builder::new()
            .stack_size(DEEP_NESTING_STACK_BYTES)
            .spawn(move || normalize(&text, WideNumberMode::Round).map(|out| out.len()))
            .expect("a worker thread can be spawned")
            .join()
            .expect("the worker thread returns rather than unwinding")
    }

    #[test]
    fn a_json_document_nested_past_every_stack_normalizes_and_drops() {
        if std::env::var_os(DEEP_NESTING_CHILD).is_some() {
            let arrays = format!("{}{}", "[".repeat(DEEP_NESTING), "]".repeat(DEEP_NESTING));
            let objects = format!(
                "{}1{}",
                "{\"k\":".repeat(DEEP_NESTING),
                "}".repeat(DEEP_NESTING),
            );
            let measured = (
                normalized_length_off_a_small_stack(arrays),
                normalized_length_off_a_small_stack(objects),
            );
            assert_eq!(
                measured,
                (Ok(DEEP_NESTING * 2), Ok(DEEP_NESTING * 6 + 1)),
                "`normalize` must accept what the reference accepts, and must do it through \
                 arrays and objects alike: asked both of these as `SELECT JSON '...'` on \
                 2026-08-04, `googlesql-frontend` built each literal and its dump matched this \
                 port's. It is the reference that gives out first, dying between 85000 and 90000 \
                 brackets, so a depth limit here would reject SQL upstream resolves.",
            );
            println!("{DEEP_NESTING_NORMALIZED}{DEEP_NESTING} deep");
            return;
        }
        let exe = std::env::current_exe().expect("the running test binary has a path");
        let child = std::process::Command::new(&exe)
            .args(["--nocapture", DEEP_NESTING_TEST])
            .env(DEEP_NESTING_CHILD, "1")
            .output()
            .expect("the running test binary can be run again");
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains(DEEP_NESTING_NORMALIZED),
            "A `JSON '...'` literal is one string token, so its nesting is invisible to \
             `Parser::recurse` and no `MAX_RECURSION_DEPTH` charge is ever made for it. While \
             `value`, `Json::write` and `Json`'s drop glue recursed once per bracket, \
             {DEEP_NESTING} of them overflowed the stack and the process died of SIGABRT, which \
             no `catch_unwind` can see — so this pin re-runs the test binary and reads the \
             child's exit status instead. {DEEP_NESTING_STACK_BYTES} bytes of worker stack is \
             far under the roughly 8 MiB the recursive parser wanted for a mere 31000 brackets \
             (measured 2026-08-04), so a return to recursion cannot pass by accident.\n\
             status: {:?}\nstdout:\n{stdout}\nstderr:\n{}",
            child.status,
            String::from_utf8_lossy(&child.stderr),
        );
    }

    #[test]
    fn the_exact_mode_rejects_a_number_whose_grisu2_rendering_denotes_a_different_decimal() {
        let exact = |input: &str| normalize(input, WideNumberMode::Exact);
        let round = |input: &str| normalize(input, WideNumberMode::Round);

        #[rustfmt::skip]
        let cases = [
            ("1e23", "9.999999999999999e+22"),
            ("1523.3523546364323253e2", "152335.23546364324"),
            ("-1523.3523546364323253e-2", "-15.233523546364323"),
            ("-1.003502000000000000000000001", "-1.003502"),
            ("1e-500", "0.0"),
            ("0.142857142857142857142857142857142857", "0.14285714285714285"),
            ("123456789012345678901234567890", "1.2345678901234568e+29"),
        ];
        for (input, rendered) in cases {
            assert_eq!(
                round(input).as_deref(),
                Ok(rendered),
                "`round` stores the Grisu2 rendering of {input} without comparing anything back"
            );
            assert_eq!(
                exact(input).unwrap_err(),
                format!("Input number: {input} cannot round-trip through string representation"),
                "`CheckNumberRoundtrip` compares the input's decimal value against the decimal \
                 value of `JSONValue(val).ToString()`, which is nlohmann's Grisu2 and not a \
                 shortest-round-trip encoder. Every input here reads back as the same double and \
                 still denotes a different decimal from the string `dump()` writes. The first four \
                 rows and `1e-500` are upstream's own `json_value_test.cc` failure list; the sixth \
                 is `analyzer/testdata/literals.test`'s JSON_STRICT_NUMBER_PARSING case; the \
                 seventh is an integer too wide for uint64, which nlohmann's lexer therefore hands \
                 over as a float token"
            );
        }

        for accepted in [
            "1.5",
            "0.5",
            "-0.0",
            "1e2",
            "100",
            "0.0500",
            "1.7976931348623157e308",
            "5e-324",
            "18446744073709551615",
            "-9223372036854775808",
            "0",
        ] {
            assert_eq!(
                exact(accepted).as_deref(),
                round(accepted).as_deref(),
                "{accepted} round-trips, so both modes answer the same normalization"
            );
            assert!(exact(accepted).is_ok(), "{accepted}");
        }
        assert_eq!(
            exact("18446744073709551615").as_deref(),
            Ok("18446744073709551615"),
            "an integer inside uint64 is never a float token, so no roundtrip check runs on it \
             at all -- which is why the neighbouring 30-digit integer above is rejected and this \
             one is not"
        );

        let too_long = format!("1.0{}1", "0".repeat(1500));
        assert_eq!(
            exact(&too_long).unwrap_err(),
            format!("Input number {too_long} is too long."),
            "the 1500-character gate is checked before anything is compared"
        );
        assert!(
            round(&too_long).is_ok(),
            "the length gate belongs to the check, not to the parse"
        );

        let too_fine = format!("1.0{}1", "0".repeat(1074));
        assert_eq!(
            exact(&too_fine).unwrap_err(),
            format!("Failed to parse {too_fine} . word_count: 79 scale: 1074 trim_mode:0"),
            "`ParseJSONNumber` scales by 10^1074 under `DigitTrimMode::kError`, so a non-zero digit \
             past the 1074th fractional place is a parse failure rather than a rounding. \
             `trim_mode` streams as an int because `internal::DigitTrimMode` is a plain enum \
             (`public/numeric_constants.h:26`) and `kError` is its first value"
        );
        assert_eq!(
            exact(&format!("1.0{}", "0".repeat(1074))).as_deref(),
            Ok("1.0"),
            "trailing zeros past the scale are discarded rather than rejected -- kError rejects a \
             non-zero digit only"
        );

        assert_eq!(
            exact("1e1000").unwrap_err(),
            "number overflow parsing '1e1000'",
            "the non-finite gate is nlohmann's own and runs in both modes, ahead of the mode"
        );
        assert_eq!(exact("1e1000"), round("1e1000"));

        assert_eq!(
            exact(r#"{"a":[1e23,2]}"#).unwrap_err(),
            "Input number: 1e23 cannot round-trip through string representation",
            "one bad number anywhere aborts the whole document"
        );

        for absurd in [
            "1e-9223372036854775808",
            "0.001e-9223372036854775808",
            "1e-99999999999999999999",
            "1e-1075",
        ] {
            assert_eq!(
                exact(absurd).unwrap_err(),
                super::failed_to_parse(absurd),
                "an exponent far below the 1074 scale is a parse failure and never a panic. \
                 `ParseExponent` clamps such a written exponent to i64::MIN and the kError \
                 sweep then finds a non-zero digit it never consumed, so upstream answers \
                 `Failed to parse` here too. The decimal place is accumulated with checked \
                 arithmetic for exactly this input: a mantissa whose leading zeros outnumber \
                 its integer digits subtracts from an already-minimal exponent"
            );
            assert!(
                round(absurd).is_ok(),
                "{absurd} still parses to a finite double, so `Round` stores it"
            );
        }
    }
}
