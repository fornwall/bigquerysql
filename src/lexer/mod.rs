//! Splits SQL into tokens as GoogleSQL's lexer does, with its error messages.
//!
//! The parser lexes the whole input before parsing. A few tokens depend on their
//! neighbours: a `.` after a name separates path components, where elsewhere `.5` is a
//! number; a word directly after a number, as in `1d`, is an alias attached to it; and
//! `name:` opens a script label only where a statement starts. The parser corrects those
//! tokens where it knows better than the lexer that a statement or clause begins.

pub(crate) mod keyword;
pub(crate) mod string;
pub(crate) mod token;

use crate::ascii::{is_identifier_byte, is_identifier_start};
use crate::error::{Error, ErrorKind, Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::string::LiteralPrefix;
use std::fmt;
use token::{Token, TokenKind};

/// The tokens of `sql` from byte `from` on, ending in [`TokenKind::Eof`]. Lexing stops at the
/// first error, returned beside the tokens before it: the parser may fail on those first.
pub(crate) fn lex(sql: &str, from: usize) -> (Vec<Token>, Option<Error>) {
    const MAX_RESERVED_TOKENS: usize = 1 << 16;
    let lexer = Lexer {
        src: sql.as_bytes(),
        text: sql,
        pos: from,
        tokens: Vec::with_capacity(((sql.len() - from) / 4 + 8).min(MAX_RESERVED_TOKENS)),
        after_path_dot: false,
        starts_the_input: from == 0,
    };
    lexer.run()
}

struct Lexer<'a> {
    src: &'a [u8],
    text: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    after_path_dot: bool,
    starts_the_input: bool,
}

/// Makes the word at `at` a script label if a `:` and a loop or block keyword follow it.
pub(crate) fn mark_script_label(tokens: &mut [Token], at: usize) {
    let [label, colon, head, ..] = &mut tokens[at..] else {
        return;
    };
    let labelled = matches!(
        head.kind.keyword(),
        Some(kw::BEGIN | kw::FOR | kw::LOOP | kw::REPEAT | kw::WHILE)
    );
    if colon.kind == TokenKind::Colon && labelled {
        label.kind = match label.kind {
            TokenKind::Keyword(_) => TokenKind::ScriptLabelIsReservedKeyword,
            TokenKind::Identifier { .. } => TokenKind::ScriptLabel,
            other => other,
        };
    }
}

impl Lexer<'_> {
    fn error(&self, start: usize, end: usize, message: impl fmt::Display) -> Error {
        let message = format!("Syntax error: {message}");
        Error::in_source(ErrorKind::Lex, self.text, Span::new(start, end), message)
    }

    fn run(mut self) -> (Vec<Token>, Option<Error>) {
        let error = loop {
            if let Err(error) = self.skip_trivia() {
                break Some(error);
            }
            let start = self.pos;
            if start == self.src.len() {
                break None;
            }
            if let Err(error) = self.scan_token() {
                self.pos = start;
                break Some(error);
            }
        };
        self.push(TokenKind::Eof, self.pos);
        (self.tokens, error)
    }

    /// Adds the token from `start` to the current position.
    fn push(&mut self, kind: TokenKind, start: usize) {
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.pos),
        });
    }

    fn last_kind(&self) -> Option<TokenKind> {
        self.tokens.last().map(|token| token.kind)
    }

    /// Whether the last token is a word naming a parameter or system variable, split from
    /// its `@` or `@@`.
    fn last_word_follows_at_sign(&self) -> bool {
        matches!(
            self.tokens.iter().nth_back(1).map(|token| token.kind),
            Some(TokenKind::AtSign | TokenKind::DoubleAt)
        )
    }

    /// Whether a `.` here separates the components of a path.
    fn after_path_component(&self) -> bool {
        match self.last_kind() {
            Some(
                TokenKind::Identifier { .. }
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::PositionalParameter
                | TokenKind::NamedParameter
                | TokenKind::SystemVariable,
            ) => true,
            Some(TokenKind::Keyword(_)) => self.last_word_follows_at_sign(),
            Some(TokenKind::AttachedAlias(keyword)) => !keyword.is_some_and(Keyword::is_reserved),
            _ => false,
        }
    }

    fn byte_at(&self, at: usize) -> Option<u8> {
        self.src.get(at).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.byte_at(self.pos + ahead)
    }

    fn peek(&self) -> Option<u8> {
        self.peek_at(0)
    }

    fn skip_while(&mut self, matches: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&matches) {
            self.pos += 1;
        }
    }

    fn skip_digits(&mut self) {
        self.skip_while(|b| b.is_ascii_digit());
    }

    fn at_hex_integer(&self, at: usize) -> bool {
        self.byte_at(at) == Some(b'0')
            && matches!(self.byte_at(at + 1), Some(b'x' | b'X'))
            && self.byte_at(at + 2).is_some_and(|b| b.is_ascii_hexdigit())
    }

    /// Skips whitespace and comments.
    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0B | 0x0C) => self.pos += 1,
                Some(b'#') => self.skip_line_comment(),
                Some(b'-') if self.peek_at(1) == Some(b'-') => self.skip_line_comment(),
                Some(b'/') if self.peek_at(1) == Some(b'*') => self.skip_block_comment()?,
                Some(0x80..) => match self.text[self.pos..].chars().next() {
                    Some(
                        space @ ('\u{A0}'
                        | '\u{2000}'..='\u{200A}'
                        | '\u{202F}'
                        | '\u{205F}'
                        | '\u{3000}'),
                    ) => self.pos += space.len_utf8(),
                    _ => return Ok(()),
                },
                _ => return Ok(()),
            }
        }
    }

    fn skip_line_comment(&mut self) {
        self.skip_while(|b| b != b'\n' && b != b'\r');
    }

    fn skip_block_comment(&mut self) -> Result<()> {
        match self.text[self.pos + 2..].find("*/") {
            Some(len) => {
                self.pos += len + 4;
                Ok(())
            }
            None => Err(self.error(self.pos, self.src.len(), "Unclosed comment")),
        }
    }

    fn scan_token(&mut self) -> Result<()> {
        let start = self.pos;
        let after_path_dot = std::mem::take(&mut self.after_path_dot);
        match self.src[start] {
            b'\'' | b'"' | b'r' | b'R' | b'b' | b'B'
                if let Some(prefix) = LiteralPrefix::of(&self.src[start..]) =>
            {
                return self.scan_string_literal(prefix);
            }
            b'`' => return self.scan_quoted_identifier(),
            b if after_path_dot && is_identifier_byte(b) => self.scan_path_component(),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.scan_word(),
            b'0'..=b'9' => self.scan_number(),
            b'.' => self.scan_dot(),
            b'@' => self.scan_parameter(),
            b'$' => self.scan_dollar(),
            _ => return self.scan_operator(),
        }
        Ok(())
    }

    fn scan_dot(&mut self) {
        let separates_path = self.after_path_component();
        let start = self.pos;
        if !separates_path
            && self.peek_at(1).is_some_and(|b| b.is_ascii_digit())
            && !self.at_hex_integer(start + 1)
        {
            return self.scan_number();
        }
        self.pos += 1;
        self.push(TokenKind::Dot, start);
        self.after_path_dot = separates_path;
    }

    fn scan_word(&mut self) {
        let start = self.pos;
        self.skip_while(is_identifier_byte);
        let keyword = keyword::lookup(&self.src[start..self.pos]);
        let attached = self.tokens.last().is_some_and(|last| {
            matches!(last.kind, TokenKind::IntLiteral | TokenKind::FloatLiteral)
                && last.span.end == start
                && self.src[start - 1] != b'.'
        });
        if attached {
            return self.push(TokenKind::AttachedAlias(keyword), start);
        }
        self.push(TokenKind::word(keyword), start);
        if keyword.is_some()
            && let Some(label) = self.tokens.len().checked_sub(3)
            && self.starts_statement(label)
        {
            mark_script_label(&mut self.tokens, label);
        }
    }

    /// Whether the token before token `at` is one that a script statement can follow.
    fn starts_statement(&self, at: usize) -> bool {
        match at.checked_sub(1) {
            None => self.starts_the_input,
            Some(previous) => matches!(
                self.tokens[previous].kind,
                TokenKind::Semicolon | TokenKind::Keyword(kw::THEN | kw::ELSE)
            ),
        }
    }

    /// Scans a word or number after a path's `.` as one identifier, such as `2daysago`.
    fn scan_path_component(&mut self) {
        let start = self.pos;
        self.skip_digits();
        if LiteralPrefix::of(&self.src[self.pos..]).is_none() {
            self.skip_while(is_identifier_byte);
        }
        self.push(TokenKind::word(None), start);
    }

    /// Skips the text of a literal or quoted identifier up to `quote` and returns whether
    /// the quote is there; without `multiline`, a line break ends the text too early.
    fn skip_quoted_text(&mut self, quote: &[u8], multiline: bool) -> bool {
        while let Some(b) = self.peek() {
            self.pos += match b {
                b'\\' => match (self.peek_at(1), self.peek_at(2)) {
                    (None, _) => return false,
                    (Some(b'\r'), Some(b'\n')) => 3,
                    _ => 2,
                },
                b'\n' | b'\r' if !multiline => return false,
                _ if b == quote[0] && self.src[self.pos..].starts_with(quote) => return true,
                _ => 1,
            };
        }
        false
    }

    /// Reports the first malformed escape in the literal text from `start` on.
    fn check_escapes(&self, start: usize, end: usize, prefix: LiteralPrefix) -> Result<()> {
        let content = &self.src[start..end];
        if prefix.raw || !content.contains(&b'\\') {
            return Ok(());
        }
        string::decode(content, prefix)
            .map(drop)
            .map_err(|e| self.error(start + e.offset, self.pos, e.message))
    }

    fn scan_quoted_identifier(&mut self) -> Result<()> {
        let start = self.pos;
        self.pos += 1;
        if !self.skip_quoted_text(b"`", false) {
            return Err(self.error(start, self.src.len(), "Unclosed identifier literal"));
        }
        let end = self.pos;
        self.pos += 1;
        if end == start + 1 {
            return Err(self.error(start, self.pos, "Invalid empty identifier"));
        }
        self.check_escapes(start + 1, end, LiteralPrefix::default())?;
        let kind = TokenKind::Identifier {
            quoted: true,
            keyword: None,
        };
        self.push(kind, start);
        Ok(())
    }

    fn scan_string_literal(&mut self, prefix: LiteralPrefix) -> Result<()> {
        let start = self.pos;
        let quotes = &self.src[start + prefix.len()..];
        let triple = matches!(quotes, [a, b, c, ..] if a == b && b == c);
        let quote = &quotes[..if triple { 3 } else { 1 }];
        self.pos += prefix.len() + quote.len();
        let content = self.pos;
        if !self.skip_quoted_text(quote, triple) {
            let triple_quoted = if triple { "triple-quoted " } else { "" };
            return Err(self.error(
                start,
                self.src.len(),
                format!("Unclosed {triple_quoted}{}", prefix.noun()),
            ));
        }
        let end = self.pos;
        self.pos += quote.len();
        self.check_escapes(content, end, prefix)?;
        let kind = if prefix.bytes {
            TokenKind::BytesLiteral
        } else {
            TokenKind::StringLiteral
        };
        self.push(kind, start);
        Ok(())
    }

    fn scan_number(&mut self) {
        let start = self.pos;
        if self.at_hex_integer(start) {
            self.pos += 2;
            self.skip_while(|b| b.is_ascii_hexdigit());
            return self.push(TokenKind::IntLiteral, start);
        }
        let mut kind = TokenKind::IntLiteral;
        self.skip_digits();
        if self.peek() == Some(b'.') {
            kind = TokenKind::FloatLiteral;
            self.pos += 1;
            if !self.at_hex_integer(self.pos) {
                self.skip_digits();
            }
        }
        if let Some(end) = self.exponent_end() {
            kind = TokenKind::FloatLiteral;
            self.pos = end;
        }
        self.push(kind, start);
    }

    /// The end of the exponent at the current position, if there is one: in `1e5x` the `e5x`
    /// is an alias.
    fn exponent_end(&self) -> Option<usize> {
        if !matches!(self.peek()?, b'e' | b'E') {
            return None;
        }
        let signed = matches!(self.peek_at(1), Some(b'+' | b'-'));
        let digits = self.pos + 1 + usize::from(signed);
        if signed && self.at_hex_integer(digits) {
            return None;
        }
        let len = self.src[digits..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let end = digits + len;
        let is_word = !signed && self.byte_at(end).is_some_and(is_identifier_start);
        (len > 0 && !is_word).then_some(end)
    }

    fn scan_parameter(&mut self) {
        let start = self.pos;
        let system = self.peek_at(1) == Some(b'@');
        self.pos += if system { 2 } else { 1 };
        let named = self.peek().is_some_and(is_identifier_start);
        if named {
            self.skip_while(is_identifier_byte);
        }
        let kind = match (system, named) {
            (false, false) => TokenKind::AtSign,
            (true, false) => TokenKind::DoubleAt,
            (false, true) => TokenKind::NamedParameter,
            (true, true) => TokenKind::SystemVariable,
        };
        self.push(kind, start);
    }

    fn scan_dollar(&mut self) {
        let start = self.pos;
        let src = self.src;
        let names_at = |at: usize| src.get(at).is_some_and(|&b| is_identifier_start(b));
        let builtin = self.peek_at(1) == Some(b'$') && names_at(start + 2);
        self.pos += if builtin { 2 } else { 1 };
        if names_at(self.pos) {
            self.skip_while(is_identifier_byte);
        } else {
            self.skip_digits();
        }
        let kind = if self.pos == start + 1 {
            TokenKind::Dollar
        } else {
            TokenKind::MacroToken
        };
        self.push(kind, start);
    }

    fn scan_operator(&mut self) -> Result<()> {
        let start = self.pos;
        let b = self.src[start];
        // `>>=` is `>` and `>=`, and `<>=` is `<` and `>=`.
        let before_eq = self.peek_at(2) == Some(b'=');
        let (kind, len) = match (b, self.peek_at(1)) {
            (b'?', Some(b':')) if self.peek_at(2) == Some(b':') => (TokenKind::SafeDoubleColon, 3),
            (b'!', Some(b'=')) => (TokenKind::NotEq, 2),
            (b'<', Some(b'>')) if !before_eq && !self.after_struct_keyword() => {
                (TokenKind::NotEqAngle, 2)
            }
            (b'=', Some(b'>')) => (TokenKind::FatArrow, 2),
            (b'<', Some(b'=')) => (TokenKind::LtEq, 2),
            (b'>', Some(b'=')) => (TokenKind::GtEq, 2),
            (b'<', Some(b'<')) => (TokenKind::Shl, 2),
            (b'>', Some(b'>')) if !before_eq => (TokenKind::Shr, 2),
            (b'|', Some(b'|')) => (TokenKind::ConcatOp, 2),
            (b'+', Some(b'=')) => (TokenKind::PlusEq, 2),
            (b'-', Some(b'=')) => (TokenKind::MinusEq, 2),
            (b'-', Some(b'>')) => (TokenKind::Arrow, 2),
            (b'|', Some(b'>')) => (TokenKind::PipeOperator, 2),
            (b'*', Some(b'*')) => (TokenKind::DoubleStar, 2),
            (b':', Some(b':')) => (TokenKind::DoubleColon, 2),
            (b'?', _) => (TokenKind::PositionalParameter, 1),
            (b',', _) => (TokenKind::Comma, 1),
            (b'(', _) => (TokenKind::LParen, 1),
            (b')', _) => (TokenKind::RParen, 1),
            (b'[', _) => (TokenKind::LBracket, 1),
            (b']', _) => (TokenKind::RBracket, 1),
            (b'{', _) => (TokenKind::LBrace, 1),
            (b'}', _) => (TokenKind::RBrace, 1),
            (b';', _) => (TokenKind::Semicolon, 1),
            (b'*', _) => (TokenKind::Star, 1),
            (b'+', _) => (TokenKind::Plus, 1),
            (b'-', _) => (TokenKind::Minus, 1),
            (b'/', _) => (TokenKind::Slash, 1),
            (b'%', _) => (TokenKind::Percent, 1),
            (b'=', _) => (TokenKind::Eq, 1),
            (b'<', _) => (TokenKind::Lt, 1),
            (b'>', _) => (TokenKind::Gt, 1),
            (b'&', _) => (TokenKind::Amp, 1),
            (b'|', _) => (TokenKind::Pipe, 1),
            (b':', _) => {
                if let Some(last) = self.tokens.last_mut()
                    && last.kind == TokenKind::Star
                {
                    last.kind = TokenKind::UpdateManyStar;
                }
                (TokenKind::Colon, 1)
            }
            (b'!', _) => (TokenKind::Excl, 1),
            (b'\\', _) => (TokenKind::Backslash, 1),
            (b'^', _) => (TokenKind::Caret, 1),
            (b'~', _) => (TokenKind::Tilde, 1),
            _ => {
                let char_len = self.text[start..].chars().next().map_or(1, char::len_utf8);
                return Err(self.error(
                    start,
                    start + char_len,
                    format!("Illegal input character \"{}\"", c_escape(b)),
                ));
            }
        };
        self.pos += len;
        self.push(kind, start);
        Ok(())
    }

    fn after_struct_keyword(&self) -> bool {
        self.last_kind() == Some(TokenKind::Keyword(kw::STRUCT))
            && !self.last_word_follows_at_sign()
    }
}

/// `b` as Abseil's `CEscape` writes it, with an octal escape for an unprintable byte.
pub(crate) fn c_escape(b: u8) -> String {
    match b {
        b' '..=b'~' | b'\n' | b'\r' | b'\t' => b.escape_ascii().to_string(),
        _ => format!("\\{b:03o}"),
    }
}

#[cfg(test)]
mod tests {
    use super::keyword::kw;
    use super::{TokenKind, c_escape, lex};
    use crate::error::{Error, ErrorKind, Position, Span};

    /// The kinds of the tokens of `sql`, with the text of those a kind does not determine.
    fn tokens(sql: &str) -> Vec<(TokenKind, &str)> {
        let (tokens, error) = lex(sql, 0);
        assert!(error.is_none(), "lex({sql:?}) failed: {error:?}");
        let last = tokens.last().expect("the tokens end in Eof");
        assert_eq!(last.span, Span::new(sql.len(), sql.len()), "{sql:?}");
        tokens[..tokens.len() - 1]
            .iter()
            .map(|token| (token.kind, token.span.text(sql)))
            .collect()
    }

    fn lex_error(sql: &str) -> Error {
        lex(sql, 0).1.expect("expected a lex error")
    }

    const SELECT: (TokenKind, &str) = (TokenKind::Keyword(kw::SELECT), "select");

    fn name(source: &str) -> (TokenKind, &str) {
        let kind = TokenKind::Identifier {
            quoted: false,
            keyword: None,
        };
        (kind, source)
    }

    fn int(source: &str) -> (TokenKind, &str) {
        (TokenKind::IntLiteral, source)
    }

    fn float(source: &str) -> (TokenKind, &str) {
        (TokenKind::FloatLiteral, source)
    }

    fn alias(source: &str) -> (TokenKind, &str) {
        (TokenKind::AttachedAlias(None), source)
    }

    const DOT: (TokenKind, &str) = (TokenKind::Dot, ".");

    #[test]
    fn the_reservation_is_bounded_however_long_the_input() {
        let (tokens, _) = lex(&" ".repeat(8 << 20), 0);
        assert!(tokens.capacity() * size_of::<super::Token>() <= 2 << 20);
        let dense = ";".repeat(4000);
        assert_eq!(lex(&dense, 0).0.len(), dense.len() + 1);
    }

    #[test]
    fn an_error_leaves_the_tokens_before_it() {
        for (sql, valid_prefix) in [
            ("SELECT 1", "SELECT 1"),
            (r"SELECT '\q'", "SELECT "),
            ("SELECT `abc", "SELECT "),
            ("SELECT /* abc", "SELECT "),
            ("SELECT \u{1680}", "SELECT "),
        ] {
            let (tokens, error) = lex(sql, 0);
            assert_eq!(tokens, lex(valid_prefix, 0).0, "{sql:?}");
            assert_eq!(error.is_none(), sql == valid_prefix, "{sql:?}");
        }
    }

    #[test]
    fn ascii_and_unicode_whitespace_separates_tokens() {
        for space in [
            " ", "\n", "\r", "\t", "\x08", "\x0C", "\x0B", "\u{00A0}", "\u{2000}", "\u{2001}",
            "\u{2002}", "\u{2003}", "\u{2004}", "\u{2005}", "\u{2006}", "\u{2007}", "\u{2008}",
            "\u{2009}", "\u{200A}", "\u{202F}", "\u{205F}", "\u{3000}",
        ] {
            let sql = format!("select{space}1{space}#{space}comment");
            assert_eq!(tokens(&sql)[..2], [SELECT, int("1")], "{space:?}");
        }
    }

    #[test]
    fn excluded_unicode_spaces_are_not_whitespace() {
        #[rustfmt::skip]
        let cases = [("\u{1680}", "\\341"), ("\u{180E}", "\\341"), ("\u{200B}", "\\342"), ("\u{FEFF}", "\\357")];
        for (space, byte) in cases {
            let error = lex_error(&format!("select{space}1"));
            assert_eq!(error.kind(), ErrorKind::Lex, "{space:?}");
            assert_eq!(
                error.message(),
                format!("Syntax error: Illegal input character \"{byte}\""),
                "{space:?}",
            );
        }
    }

    #[test]
    fn a_line_comment_ends_at_a_lone_carriage_return() {
        for sql in ["select 1 # c\rt", "select 1 -- c\rt"] {
            assert_eq!(tokens(sql), [SELECT, int("1"), name("t")], "{sql:?}");
        }
    }

    #[test]
    fn a_backslash_before_crlf_escapes_the_whole_pair() {
        for sql in ["select 'a\\\r\nb'", "select `a\\\r\nb`"] {
            let error = lex_error(sql);
            assert_eq!(error.kind(), ErrorKind::Lex, "{sql:?}");
            assert_eq!(
                error.message(),
                "Syntax error: Illegal escaped newline",
                "{sql:?}"
            );
        }
        let raw = (TokenKind::StringLiteral, "r'a\\\r\nb'");
        assert_eq!(tokens("select r'a\\\r\nb'"), [SELECT, raw]);
    }

    #[test]
    fn neighbours_decide_how_words_and_numbers_lex() {
        let bytes = (TokenKind::BytesLiteral, "b'x'");
        let string = (TokenKind::StringLiteral, "r'x'");
        #[rustfmt::skip]
        let cases = [
            // A literal's prefix ends the token before it.
            ("1b'x'", vec![int("1"), bytes]), ("1.5r'x'", vec![float("1.5"), string]),
            ("1b", vec![int("1"), alias("b")]), ("a.1b'x'", vec![name("a"), DOT, name("1"), bytes]),
            // A path component is one identifier, even if it starts with a digit or is a keyword.
            ("a.123", vec![name("a"), DOT, name("123")]), ("a.2daysago", vec![name("a"), DOT, name("2daysago")]),
            ("a.0x1f", vec![name("a"), DOT, name("0x1f")]), ("a.0xg", vec![name("a"), DOT, name("0xg")]),
            ("a.555_", vec![name("a"), DOT, name("555_")]), ("a.2_3", vec![name("a"), DOT, name("2_3")]),
            ("a.   456", vec![name("a"), DOT, name("456")]), ("x.all", vec![name("x"), DOT, name("all")]),
            ("x.select", vec![name("x"), DOT, name("select")]), ("x.options", vec![name("x"), DOT, name("options")]),
            ("a.b 1.5", vec![name("a"), DOT, name("b"), float("1.5")]),
            ("a.1 234abc", vec![name("a"), DOT, name("1"), int("234"), alias("abc")]),
            ("a.b.1e5", vec![name("a"), DOT, name("b"), DOT, name("1e5")]),
            ("1abc.5", vec![int("1"), alias("abc"), DOT, name("5")]),
            // Off a path, a leading dot starts a number, but does not fuse with a hex integer.
            ("select .5", vec![SELECT, float(".5")]), ("1 .5", vec![int("1"), float(".5")]),
            ("a..5", vec![name("a"), DOT, float(".5")]), (".0x1", vec![DOT, int("0x1")]),
            (".0x", vec![float(".0"), alias("x")]), ("1.a", vec![float("1."), name("a")]),
        ];
        for (sql, want) in cases {
            assert_eq!(tokens(sql), want, "{sql:?}");
        }
        for sql in ["f(x).5", "[1][0].5", "?.5", "@p.5", "@@v.5", "@ select.5"] {
            assert!(tokens(sql).ends_with(&[DOT, name("5")]), "{sql:?}");
        }
    }

    #[test]
    fn a_nonreserved_keyword_is_an_identifier_that_knows_its_keyword() {
        let options = |quoted, keyword| TokenKind::Identifier { quoted, keyword };
        #[rustfmt::skip]
        let cases = [("options", options(false, Some(kw::OPTIONS))), ("`options`", options(true, None))];
        for (sql, want) in cases {
            assert_eq!(tokens(sql), [(want, sql)]);
        }
    }

    #[test]
    fn a_parameter_name_starts_with_a_letter_or_underscore_and_an_at_alone_is_a_token() {
        for (sql, first) in [
            ("@a1", (TokenKind::NamedParameter, "@a1")),
            ("@_1", (TokenKind::NamedParameter, "@_1")),
            ("@@FULL", (TokenKind::SystemVariable, "@@FULL")),
            ("@@1", (TokenKind::DoubleAt, "@@")),
            ("@@1.a", (TokenKind::DoubleAt, "@@")),
            ("@@0x5", (TokenKind::DoubleAt, "@@")),
            ("@@1d", (TokenKind::DoubleAt, "@@")),
            ("@@", (TokenKind::DoubleAt, "@@")),
            ("@1", (TokenKind::AtSign, "@")),
            ("@{a=b}", (TokenKind::AtSign, "@")),
            ("@.1", (TokenKind::AtSign, "@")),
            ("@", (TokenKind::AtSign, "@")),
            ("@ 5", (TokenKind::AtSign, "@")),
            ("$macro", (TokenKind::MacroToken, "$macro")),
            ("$$builtin", (TokenKind::MacroToken, "$$builtin")),
            ("$123", (TokenKind::MacroToken, "$123")),
            ("$$1", (TokenKind::Dollar, "$")),
        ] {
            assert_eq!(tokens(sql)[0], first, "{sql:?}");
        }
    }

    #[test]
    fn a_question_mark_before_two_colons_is_one_safe_cast_token() {
        let parameter = (TokenKind::PositionalParameter, "?");
        let cast = (TokenKind::DoubleColon, "::");
        let safe_cast = (TokenKind::SafeDoubleColon, "?::");
        let colon = (TokenKind::Colon, ":");
        for (sql, want) in [
            ("1::t", vec![int("1"), cast, name("t")]),
            ("1:::t", vec![int("1"), cast, colon, name("t")]),
            ("1: :t", vec![int("1"), colon, colon, name("t")]),
            ("1?::t", vec![int("1"), safe_cast, name("t")]),
            ("??::t", vec![parameter, safe_cast, name("t")]),
            ("?:t", vec![parameter, colon, name("t")]),
            ("? ::t", vec![parameter, cast, name("t")]),
        ] {
            assert_eq!(tokens(sql), want, "{sql:?}");
        }
    }

    #[test]
    fn an_illegal_character_error_spans_the_whole_character_but_names_one_byte() {
        #[rustfmt::skip]
        let cases = [
            ("SELECT é", "\\303", Span::new(7, 9), 8), ("SELECT 🙂", "\\360", Span::new(7, 11), 8),
            ("SELECT `é` é", "\\303", Span::new(12, 14), 12),
        ];
        for (sql, byte, span, column) in cases {
            let error = lex_error(sql);
            assert_eq!(
                error.message(),
                format!("Syntax error: Illegal input character \"{byte}\"")
            );
            assert_eq!(error.span(), Some(span), "{sql:?}");
            let position = Position { line: 1, column };
            assert_eq!(error.position(), Some(position), "{sql:?}");
        }
    }

    #[test]
    fn c_escape_renders_every_class_absl_cescape_does() {
        #[rustfmt::skip]
        let cases = [
            (b'\n', "\\n"), (b'\r', "\\r"), (b'\t', "\\t"), (b'"', "\\\""), (b'\'', "\\'"), (b'\\', "\\\\"),
            (b' ', " "), (b'~', "~"), (b'A', "A"), (0x00, "\\000"), (0x07, "\\007"), (0x1f, "\\037"),
            (0x7f, "\\177"), (0xC3, "\\303"), (0xE2, "\\342"), (0xF0, "\\360"), (0xFF, "\\377"),
        ];
        for (byte, want) in cases {
            assert_eq!(c_escape(byte), want, "byte {byte:#04x}");
        }
    }

    #[test]
    fn a_script_label_follows_only_the_statement_starts_a_lexer_sees() {
        let label = |source| (TokenKind::ScriptLabel, source);
        #[rustfmt::skip]
        let cases = [
            ("lbl: BEGIN END", 0, label("lbl")), ("lbl: WHILE", 0, label("lbl")), ("lbl: LOOP", 0, label("lbl")),
            ("lbl: REPEAT", 0, label("lbl")), ("lbl: FOR", 0, label("lbl")),
            ("SELECT 1; lbl: BEGIN END", 3, label("lbl")), ("IF x THEN lbl: BEGIN END", 3, label("lbl")),
            ("IF x THEN SELECT 1; ELSE lbl: BEGIN END", 7, label("lbl")),
            ("SELECT CASE WHEN x THEN lbl: WHILE", 5, label("lbl")),
            ("`a b`: BEGIN", 0, label("`a b`")), ("`a\\`b`: BEGIN", 0, label("`a\\`b`")),
            // BigQuery does not reserve ALIGN, and accepts `align: BEGIN END;` (dry run 2026-08-01).
            ("align: BEGIN", 0, label("align")),
            ("select: BEGIN", 0, (TokenKind::ScriptLabelIsReservedKeyword, "select")),
            ("SELECT: BEGIN", 0, (TokenKind::ScriptLabelIsReservedKeyword, "SELECT")),
            ("qualify: BEGIN", 0, (TokenKind::ScriptLabelIsReservedKeyword, "qualify")),
            ("except: BEGIN", 0, (TokenKind::ScriptLabelIsReservedKeyword, "except")),
            // The parser overrides the lookback in these.
            ("BEGIN lbl: BEGIN END", 1, name("lbl")), ("LOOP lbl: BEGIN END", 1, name("lbl")),
            ("WHILE x DO lbl: BEGIN END", 3, name("lbl")), ("REPEAT lbl: BEGIN END", 1, name("lbl")),
            ("@{a=1} lbl: BEGIN END", 6, name("lbl")), ("EXPLAIN lbl: BEGIN END", 1, name("lbl")),
            ("SELECT lbl: BEGIN", 1, name("lbl")), ("(lbl: BEGIN", 1, name("lbl")), ("a.lbl: BEGIN", 2, name("lbl")),
            // Only a colon and a loop or block keyword make a label.
            ("lbl: SELECT 1", 0, name("lbl")), ("lbl: IF x THEN END IF", 0, name("lbl")),
            ("lbl BEGIN END", 0, name("lbl")), ("lbl:: BEGIN END", 0, name("lbl")), ("lbl:", 0, name("lbl")),
        ];
        for (sql, at, want) in cases {
            assert_eq!(tokens(sql)[at], want, "{sql:?}");
        }
        let sql = "@1x: BEGIN END";
        let (rest, _) = lex(sql, 2);
        assert!(
            matches!(rest[0].kind, TokenKind::Identifier { .. }),
            "lexing from the middle of the input starts no statement",
        );
    }
}
