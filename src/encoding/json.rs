//! `JSON` values: validating and normalizing JSON text as BigQuery stores it,
//! and writing JSON strings and numbers as BigQuery prints them.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;

use super::split_sign;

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

/// The values of an array or object being written.
enum Items<'a> {
    Array(std::slice::Iter<'a, Json>),
    Object(std::collections::btree_map::Iter<'a, String, Json>),
}

impl Json {
    fn write(&self, out: &mut String) {
        let mut open: Vec<Items<'_>> = Vec::new();
        let mut value = self;
        loop {
            match value {
                Self::Null => out.push_str("null"),
                Self::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
                Self::Number(v) => out.push_str(v),
                Self::String(v) => write_string(v, LineSeparators::Literal, out),
                Self::Array(values) => {
                    out.push('[');
                    open.push(Items::Array(values.iter()));
                }
                Self::Object(values) => {
                    out.push('{');
                    open.push(Items::Object(values.iter()));
                }
            }
            value = loop {
                let (item, close) = match open.last_mut() {
                    Some(Items::Array(values)) => (values.next().map(|value| (None, value)), ']'),
                    Some(Items::Object(values)) => {
                        (values.next().map(|(key, value)| (Some(key), value)), '}')
                    }
                    None => return,
                };
                let Some((key, value)) = item else {
                    out.push(close);
                    open.pop();
                    continue;
                };
                // A string ends in a quote, so only an opening bracket can end in one.
                if !out.ends_with(['[', '{']) {
                    out.push(',');
                }
                if let Some(key) = key {
                    write_string(key, LineSeparators::Literal, out);
                    out.push(':');
                }
                break value;
            };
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

#[rustfmt::skip]
const CONTROL_ESCAPES: [&str; 32] = [
    "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007",
    "\\b", "\\t", "\\n", "\\u000b", "\\f", "\\r", "\\u000e", "\\u000f",
    "\\u0010", "\\u0011", "\\u0012", "\\u0013", "\\u0014", "\\u0015", "\\u0016", "\\u0017",
    "\\u0018", "\\u0019", "\\u001a", "\\u001b", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
];

/// The start and end of the first character at or after `from` that a JSON string escapes, and
/// its escape.
fn find_escape(
    value: &[u8],
    from: usize,
    line_separators: LineSeparators,
) -> Option<(usize, usize, &'static str)> {
    (from..value.len()).find_map(|at| {
        let (length, escape) = match value[at] {
            b'"' => (1, "\\\""),
            b'\\' => (1, "\\\\"),
            control @ 0..0x20 => (1, CONTROL_ESCAPES[usize::from(control)]),
            0xe2 if line_separators == LineSeparators::Escaped => {
                match value.get(at + 1..at + 3)? {
                    [0x80, 0xa8] => (3, "\\u2028"),
                    [0x80, 0xa9] => (3, "\\u2029"),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some((at, at + length, escape))
    })
}

/// Appends `value` to `out` as a quoted JSON string, escaping `"`, `\` and
/// control characters (`\b`, `\t`, `\n`, `\f`, `\r`, otherwise `\u00XX`).
pub fn write_string(value: &str, line_separators: LineSeparators, out: &mut String) {
    out.push('"');
    let mut plain = 0;
    while let Some((start, end, escape)) = find_escape(value.as_bytes(), plain, line_separators) {
        out.push_str(&value[plain..start]);
        out.push_str(escape);
        plain = end;
    }
    out.push_str(&value[plain..]);
    out.push('"');
}

/// [`write_string`] for bytes that need not be valid UTF-8; other bytes are
/// copied unchanged.
pub fn write_string_bytes(value: &[u8], line_separators: LineSeparators, out: &mut Vec<u8>) {
    out.push(b'"');
    let mut plain = 0;
    while let Some((start, end, escape)) = find_escape(value, plain, line_separators) {
        out.extend_from_slice(&value[plain..start]);
        out.extend_from_slice(escape.as_bytes());
        plain = end;
    }
    out.extend_from_slice(&value[plain..]);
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
    Error(Cow<'static, str>),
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
            Some(_) => self.single(Token::Error("invalid literal".into())),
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
            if !scan_expected(self.bytes, &mut self.at, expected) {
                return Token::Error("invalid literal".into());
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
                return Token::Error("invalid string: missing closing quote".into());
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
                        return Token::Error(message.into());
                    }
                    plain = self.at;
                }
                0x00..=0x1f => {
                    self.at += 1;
                    return Token::Error(control_character_error(byte).into());
                }
                _ => self.at += 1,
            }
        }
    }

    fn number(&mut self) -> Token {
        self.token_start = self.at;
        let is_integer = match self.scan_number() {
            Ok(is_integer) => is_integer,
            Err(message) => {
                advance_over_error_character(self.bytes, &mut self.at);
                return Token::Error(message.into());
            }
        };
        let text = &self.text[self.token_start..self.at];
        if is_integer
            && let Ok(value) = text.parse::<i128>()
            && (i64::MIN.into()..=u64::MAX.into()).contains(&value)
        {
            return Token::Number(value.to_string());
        }
        let Some(value) = text.parse::<f64>().ok().filter(|value| value.is_finite()) else {
            return Token::NumberOverflow(format!("number overflow parsing '{text}'"));
        };
        let mut rendered = String::new();
        write_double(value, &mut rendered);
        if self.wide_numbers == WideNumberMode::Exact
            && let Err(message) = check_same_number(text, &rendered)
        {
            return Token::NumberOverflow(message);
        }
        Token::Number(rendered)
    }

    /// Returns whether the number has neither a fraction nor an exponent.
    fn scan_number(&mut self) -> Result<bool, &'static str> {
        self.consume(b'-');
        if !self.consume(b'0') && !self.consume_digits() {
            return Err("invalid number; expected digit after '-'");
        }
        let has_fraction = self.consume(b'.');
        if has_fraction && !self.consume_digits() {
            return Err("invalid number; expected digit after '.'");
        }
        let has_exponent = self.consume(b'e') || self.consume(b'E');
        if has_exponent {
            let has_sign = self.consume(b'+') || self.consume(b'-');
            if !self.consume_digits() {
                return Err(if has_sign {
                    "invalid number; expected digit after exponent sign"
                } else {
                    "invalid number; expected '+', '-', or digit after exponent"
                });
            }
        }
        Ok(!has_fraction && !has_exponent)
    }

    /// Returns whether there were any.
    fn consume_digits(&mut self) -> bool {
        let start = self.at;
        while matches!(self.bytes.get(self.at), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at > start
    }

    fn consume(&mut self, byte: u8) -> bool {
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            true
        } else {
            false
        }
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
            Self::Number(_) | Self::NumberOverflow(_) => "number literal",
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

#[cold]
fn control_character_error(byte: u8) -> String {
    #[rustfmt::skip]
    const NAMES: [&str; 32] = [
        "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "HT", "LF", "VT", "FF",
        "CR", "SO", "SI", "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM",
        "SUB", "ESC", "FS", "GS", "RS", "US",
    ];
    let index = usize::from(byte);
    let mut message = format!(
        "invalid string: control character U+{byte:04X} ({}) must be escaped to \\u{byte:04X}",
        NAMES[index]
    );
    let escape = CONTROL_ESCAPES[index];
    if escape.len() == 2 {
        write!(message, " or {escape}").expect("writing to String cannot fail");
    }
    message
}

const MAX_EXACT_NUMBER_LENGTH: usize = 1500;
const MIN_EXACT_EXPONENT: i64 = -1074;

fn check_same_number(source: &str, rendered: &str) -> Result<(), String> {
    if source.len() > MAX_EXACT_NUMBER_LENGTH {
        return Err(format!("Input number {source} is too long."));
    }
    if rendered == source {
        return Ok(());
    }
    if decimal_value(source)? == decimal_value(rendered)? {
        Ok(())
    } else {
        Err(format!(
            "Input number: {source} cannot round-trip through string representation"
        ))
    }
}

/// The sign, significant digits and exponent of the JSON number `text`.
fn decimal_value(text: &str) -> Result<(bool, String, i64), String> {
    let error = || format!("Failed to parse {text} . word_count: 79 scale: 1074 trim_mode:0");
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().map_err(|_| error())?),
        None => (text, 0),
    };
    let (negative, mantissa) = split_sign(mantissa);
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let significant = digits.trim_end_matches('0');
    if significant.is_empty() {
        return Ok((negative, String::new(), 0));
    }
    let trailing_zeros = (digits.len() - significant.len()) as i64;
    let exponent = exponent.saturating_add(trailing_zeros - fraction.len() as i64);
    if exponent < MIN_EXACT_EXPONENT {
        return Err(error());
    }
    let significant = significant.trim_start_matches('0');
    Ok((negative, significant.to_string(), exponent))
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
    let (digits, point) = super::json_dtoa::digits(value, &mut buffer);
    let count = digits.len() as i32;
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
        out.extend(std::iter::repeat_n('0', point.unsigned_abs() as usize));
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
    fn malformed_documents_report_where_they_go_wrong() {
        // Only a NUL as the first character counts as an empty input, not one after a byte order
        // mark, a space or an open bracket (googlesql-frontend, 2026-08-04).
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
            assert_eq!(got, message, "{input:?}");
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
        for (input, message) in syntax_errors {
            let got = normalize(input, WideNumberMode::Round).unwrap_err();
            assert_eq!(
                got,
                format!("syntax error while parsing {message}"),
                "{input:?}"
            );
        }
    }

    #[test]
    fn a_deeply_nested_document_normalizes_and_drops_on_a_small_stack() {
        // googlesql-frontend resolves literals this deep and overflows its stack at 90000
        // brackets (2026-08-04), so there is no depth limit. An overflow here aborts the test
        // process.
        const DEPTH: usize = 85_000;
        std::thread::Builder::new()
            .stack_size(128 << 10)
            .spawn(|| {
                let arrays = "[".repeat(DEPTH) + &"]".repeat(DEPTH);
                let objects = "{\"k\":".repeat(DEPTH) + "1" + &"}".repeat(DEPTH);
                for text in [arrays, objects] {
                    let normalized = normalize(&text, WideNumberMode::Round);
                    assert!(normalized.is_ok_and(|normalized| normalized == text));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn exact_mode_rejects_numbers_that_print_as_a_different_number() {
        let exact = |input: &str| normalize(input, WideNumberMode::Exact);
        let round = |input: &str| normalize(input, WideNumberMode::Round);

        for (input, rendered) in [
            ("1e23", "9.999999999999999e+22"),
            ("1523.3523546364323253e2", "152335.23546364324"),
            ("-1523.3523546364323253e-2", "-15.233523546364323"),
            ("-1.003502000000000000000000001", "-1.003502"),
            ("1e-500", "0.0"),
            (
                "0.142857142857142857142857142857142857",
                "0.14285714285714285",
            ),
            ("123456789012345678901234567890", "1.2345678901234568e+29"),
        ] {
            assert_eq!(round(input).as_deref(), Ok(rendered));
            assert_eq!(
                exact(input).unwrap_err(),
                format!("Input number: {input} cannot round-trip through string representation")
            );
        }
        assert_eq!(
            exact(r#"{"a":[1e23,2]}"#).unwrap_err(),
            "Input number: 1e23 cannot round-trip through string representation"
        );

        for input in [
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
            assert!(exact(input).is_ok(), "{input}");
            assert_eq!(exact(input), round(input), "{input}");
        }
        assert_eq!(
            exact("18446744073709551615").as_deref(),
            Ok("18446744073709551615")
        );

        let too_long = format!("1.0{}1", "0".repeat(1500));
        assert_eq!(
            exact(&too_long).unwrap_err(),
            format!("Input number {too_long} is too long.")
        );
        assert!(round(&too_long).is_ok());
        assert_eq!(
            exact("1e1000").unwrap_err(),
            "number overflow parsing '1e1000'"
        );
        assert_eq!(exact("1e1000"), round("1e1000"));

        let too_fine = format!("1.0{}1", "0".repeat(1074));
        for input in [
            &too_fine,
            "1e-9223372036854775808",
            "0.001e-9223372036854775808",
            "1e-99999999999999999999",
            "1e-1075",
        ] {
            assert_eq!(
                exact(input).unwrap_err(),
                format!("Failed to parse {input} . word_count: 79 scale: 1074 trim_mode:0")
            );
            assert!(round(input).is_ok(), "{input}");
        }
        // Zeros past the 1074th digit are fine.
        assert_eq!(
            exact(&format!("1.0{}", "0".repeat(1074))).as_deref(),
            Ok("1.0")
        );
    }
}
