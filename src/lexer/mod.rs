//! Splits SQL into tokens as GoogleSQL's lexer does, with its error messages.
//!
//! The parser lexes the whole input before parsing. GoogleSQL's lexer decides a few tokens
//! from their neighbours as it goes; here passes over the finished token list retag those,
//! and the parser re-lexes where it learns more.

pub(crate) mod keyword;
pub(crate) mod string;
pub(crate) mod token;

use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::string::StringLiteralFlavor;
use token::{Token, TokenKind};

#[cfg(test)]
pub(crate) fn lex(sql: &str) -> Result<Vec<Token>> {
    lex_from(sql, 0)
}

pub(crate) fn lex_deferring(sql: &str) -> (Vec<Token>, Option<Error>) {
    Lexer::new(sql, 0).run_deferring()
}

pub(crate) fn lex_from(sql: &str, from: usize) -> Result<Vec<Token>> {
    match Lexer::new(sql, from).run_deferring() {
        (tokens, None) => Ok(tokens),
        (_, Some(error)) => Err(error),
    }
}

struct Lexer<'a> {
    src: &'a [u8],
    text: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    after_path_dot: bool,
    starts_the_input: bool,
}

const LABELLABLE_HEADS: &[KeywordId] = &[
    kw!("begin"),
    kw!("for"),
    kw!("loop"),
    kw!("repeat"),
    kw!("while"),
];

fn opens_a_labellable_statement(kind: Option<&TokenKind>) -> bool {
    kind.is_some_and(|kind| LABELLABLE_HEADS.iter().any(|&head| kind.is_keyword(head)))
}

fn closes_a_script_statement(kind: &TokenKind) -> bool {
    match kind {
        TokenKind::Semicolon => true,
        TokenKind::Keyword(k) => *k == kw!("then") || *k == kw!("else"),
        _ => false,
    }
}

pub(crate) fn retag_script_label_at(tokens: &mut [Token], at: usize) {
    if !matches!(tokens.get(at + 1).map(|t| &t.kind), Some(TokenKind::Colon))
        || !opens_a_labellable_statement(tokens.get(at + 2).map(|t| &t.kind))
    {
        return;
    }
    let kind = std::mem::replace(&mut tokens[at].kind, TokenKind::Eof);
    tokens[at].kind = match kind {
        TokenKind::Keyword(_) => TokenKind::ScriptLabelIsReservedKeyword,
        TokenKind::Identifier { text, .. } => TokenKind::ScriptLabel(text),
        other => other,
    };
}

fn retag_script_label(tokens: &mut [Token], starts_the_input: bool) {
    for i in 0..tokens.len() {
        let opened = match i.checked_sub(1) {
            None => starts_the_input,
            Some(previous) => closes_a_script_statement(&tokens[previous].kind),
        };
        if opened {
            retag_script_label_at(tokens, i);
        }
    }
}

fn retag_attached_alias(tokens: &mut [Token]) {
    for i in 1..tokens.len() {
        let literal_ends_in_dot = match &tokens[i - 1].kind {
            TokenKind::IntLiteral => false,
            TokenKind::FloatLiteral { trailing_dot, .. } => *trailing_dot,
            _ => continue,
        };
        if literal_ends_in_dot || tokens[i - 1].span.end != tokens[i].span.start {
            continue;
        }
        if !matches!(
            &tokens[i].kind,
            TokenKind::Keyword(_) | TokenKind::Identifier { quoted: false, .. }
        ) {
            continue;
        }
        tokens[i].kind = TokenKind::AttachedAlias;
    }
}

fn retag_except_by_role(tokens: &mut [Token]) {
    for i in 0..tokens.len() {
        if !matches!(tokens[i].kind, TokenKind::Keyword(k) if k == kw!("except")) {
            continue;
        }
        tokens[i].kind = match tokens.get(i + 1).map(|t| &t.kind) {
            Some(TokenKind::LParen) => continue,
            Some(TokenKind::Keyword(k)) if *k == kw!("all") || *k == kw!("distinct") => {
                TokenKind::ExceptInSetOp
            }
            Some(TokenKind::AtSign) if opens_hint(tokens.get(i + 2).map(|t| &t.kind)) => {
                TokenKind::ExceptInSetOp
            }
            _ => TokenKind::ExceptInUnexpectedContext,
        };
    }
}

pub(crate) fn opens_hint(kind: Option<&TokenKind>) -> bool {
    match kind {
        Some(TokenKind::LBrace | TokenKind::IntLiteral) => true,
        Some(TokenKind::FloatLiteral { leading_dot, .. }) => !leading_dot,
        _ => false,
    }
}

fn retag_update_many_star(tokens: &mut [Token]) {
    for i in 0..tokens.len() {
        if matches!(tokens[i].kind, TokenKind::Star)
            && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Colon))
        {
            tokens[i].kind = TokenKind::UpdateManyStar;
        }
    }
}

fn initial_token_capacity(len: usize) -> usize {
    const MAX_RESERVED_TOKENS: usize = 1 << 16;
    (len / 4 + 8).min(MAX_RESERVED_TOKENS)
}

fn ident_start(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

fn ident_continue(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

impl<'a> Lexer<'a> {
    fn new(sql: &'a str, from: usize) -> Self {
        Lexer {
            src: sql.as_bytes(),
            text: sql,
            pos: from,
            tokens: Vec::new(),
            after_path_dot: false,
            starts_the_input: from == 0,
        }
    }

    fn error(&self, span: Span, message: impl Into<String>) -> Error {
        Error::lex(self.text, span, message)
    }

    fn run_deferring(mut self) -> (Vec<Token>, Option<Error>) {
        loop {
            if let Err(err) = self.skip_trivia() {
                let end = err
                    .span()
                    .expect("skip_trivia only fails on an unclosed comment, which is positioned")
                    .start;
                return (self.finish(end), Some(err));
            }
            if self.pos >= self.src.len() {
                let end = self.src.len();
                return (self.finish(end), None);
            }
            let start = self.pos;
            if let Err(err) = self.scan_token() {
                return (self.finish(start), Some(err));
            }
        }
    }

    fn finish(mut self, end: usize) -> Vec<Token> {
        self.push(TokenKind::Eof, end, end);
        retag_script_label(&mut self.tokens, self.starts_the_input);
        retag_attached_alias(&mut self.tokens);
        retag_except_by_role(&mut self.tokens);
        retag_update_many_star(&mut self.tokens);
        self.tokens
    }

    fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        if self.tokens.is_empty() && !matches!(kind, TokenKind::Eof) {
            self.tokens
                .reserve(initial_token_capacity(self.src.len() - end));
        }
        self.after_path_dot = false;
        self.tokens.push(Token {
            kind,
            span: Span::new(start, end),
        });
    }

    fn opens_path_component(&self) -> bool {
        match self.tokens.last().map(|t| &t.kind) {
            Some(
                TokenKind::Identifier { .. }
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::PositionalParameter
                | TokenKind::NamedParameter
                | TokenKind::SystemVariable,
            ) => true,
            Some(TokenKind::Keyword(_)) => self.last_keyword_is_a_sigil_name(),
            _ => false,
        }
    }

    fn last_keyword_is_a_sigil_name(&self) -> bool {
        matches!(
            self.tokens.iter().nth_back(1).map(|t| &t.kind),
            Some(TokenKind::AtSign | TokenKind::DoubleAt)
        )
    }

    fn angle_fusion_loses_to_ge(&self) -> bool {
        self.peek_at(2) == Some(b'=')
    }

    fn after_struct_keyword(&self) -> bool {
        matches!(
            self.tokens.last().map(|t| &t.kind),
            Some(TokenKind::Keyword(k)) if *k == kw!("struct")
        ) && !self.last_keyword_is_a_sigil_name()
    }

    fn byte_at(&self, i: usize) -> Option<u8> {
        self.src.get(i).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.byte_at(self.pos + ahead)
    }

    fn peek(&self) -> Option<u8> {
        self.peek_at(0)
    }

    fn take_while(&mut self, pred: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&pred) {
            self.pos += 1;
        }
    }

    fn at_hex_integer(&self, at: usize) -> bool {
        self.byte_at(at) == Some(b'0')
            && matches!(self.byte_at(at + 1), Some(b'x' | b'X'))
            && self.byte_at(at + 2).is_some_and(|b| b.is_ascii_hexdigit())
    }

    fn skip_trivia(&mut self) -> Result<()> {
        loop {
            if let Some(len) = self.whitespace_len() {
                self.pos += len;
                continue;
            }
            match self.peek() {
                Some(b'#') => self.skip_line_comment(),
                Some(b'-') if self.peek_at(1) == Some(b'-') => self.skip_line_comment(),
                Some(b'/') if self.peek_at(1) == Some(b'*') => self.skip_block_comment()?,
                _ => return Ok(()),
            }
        }
    }

    fn whitespace_len(&self) -> Option<usize> {
        let b0 = self.peek()?;
        if matches!(b0, b' ' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0C | 0x0B) {
            return Some(1);
        }
        let b1 = self.peek_at(1)?;
        match (b0, b1) {
            (0xC2, 0xA0) => return Some(2),
            (0xE2 | 0xE3, _) => {}
            _ => return None,
        }
        let b2 = self.peek_at(2)?;
        match (b0, b1, b2) {
            (0xE2, 0x80, 0x80..=0x8A) => Some(3),
            (0xE2, 0x80, 0xAF) => Some(3),
            (0xE2, 0x81, 0x9F) => Some(3),
            (0xE3, 0x80, 0x80) => Some(3),
            _ => None,
        }
    }

    fn skip_line_comment(&mut self) {
        self.take_while(|b| b != b'\n' && b != b'\r');
    }

    fn skip_block_comment(&mut self) -> Result<()> {
        let start = self.pos;
        self.pos += 2;
        while self.pos < self.src.len() {
            if self.peek() == Some(b'*') && self.peek_at(1) == Some(b'/') {
                self.pos += 2;
                return Ok(());
            }
            self.pos += 1;
        }
        Err(self.error(Span::new(start, self.src.len()), "Unclosed comment"))
    }

    fn scan_token(&mut self) -> Result<()> {
        let start = self.pos;
        let b = self.peek().unwrap();
        if let Some(prefix) = self.string_prefix() {
            return self.scan_string_literal(start, prefix);
        }
        match b {
            b'`' => return self.scan_backtick_ident(start),
            b'@' => self.scan_parameter(start),
            b'$' => self.scan_dollar(start),
            b'?' if self.peek_at(1) == Some(b':') && self.peek_at(2) == Some(b':') => {
                self.pos += 3;
                self.push(TokenKind::SafeDoubleColon, start, self.pos);
            }
            b'?' => {
                self.pos += 1;
                self.push(TokenKind::PositionalParameter, start, self.pos);
            }
            _ if self.after_path_dot && ident_continue(b) => self.scan_dot_identifier(start),
            _ if ident_start(b) => self.scan_word(start),
            _ if b.is_ascii_digit() => self.scan_number(start),
            b'.' => self.scan_dot(start),
            _ => return self.scan_operator(start),
        }
        Ok(())
    }

    fn scan_dot(&mut self, start: usize) {
        let path_dot = self.opens_path_component();
        if !path_dot
            && self.peek_at(1).is_some_and(|c| c.is_ascii_digit())
            && !self.at_hex_integer(start + 1)
        {
            self.scan_number(start);
            return;
        }
        self.pos += 1;
        self.push(TokenKind::Dot, start, self.pos);
        self.after_path_dot = path_dot;
    }

    fn scan_word(&mut self, start: usize) {
        self.take_while(ident_continue);
        match keyword::lookup(&self.src[start..self.pos]) {
            Some(kw) if kw.reserved => self.push(TokenKind::Keyword(kw.id), start, self.pos),
            word => self.push_unquoted_identifier(start, word.map(|kw| kw.id)),
        }
    }

    fn push_unquoted_identifier(&mut self, start: usize, keyword: Option<keyword::KeywordId>) {
        let kind = TokenKind::Identifier {
            text: None,
            quoted: false,
            keyword,
        };
        self.push(kind, start, self.pos);
    }

    fn scan_dot_identifier(&mut self, start: usize) {
        self.take_while(|b| b.is_ascii_digit());
        if self.string_prefix().is_none() {
            self.take_while(ident_continue);
        }
        self.push_unquoted_identifier(start, None);
    }

    fn escape_len(&self) -> Option<usize> {
        match self.peek_at(1)? {
            b'\r' if self.peek_at(2) == Some(b'\n') => Some(3),
            _ => Some(2),
        }
    }

    fn scan_backtick_ident(&mut self, start: usize) -> Result<()> {
        self.pos += 1;
        let content_start = self.pos;
        loop {
            match self.peek() {
                Some(b'`') => {
                    let content_end = self.pos;
                    self.pos += 1;
                    if content_end == content_start {
                        return Err(
                            self.error(Span::new(start, self.pos), "Invalid empty identifier")
                        );
                    }
                    let bytes = string::decode(
                        &self.src[content_start..content_end],
                        StringLiteralFlavor::Plain,
                    )
                    .map_err(|e| {
                        self.error(Span::new(content_start + e.offset, self.pos), e.message)
                    })?;
                    let name = String::from_utf8(bytes).map_err(|_| {
                        self.error(Span::new(start, self.pos), "invalid identifier")
                    })?;
                    self.push(
                        TokenKind::Identifier {
                            text: Some(name),
                            quoted: true,
                            keyword: None,
                        },
                        start,
                        self.pos,
                    );
                    return Ok(());
                }
                Some(b'\\') => match self.escape_len() {
                    Some(len) => self.pos += len,
                    None => break,
                },
                Some(b'\n' | b'\r') | None => break,
                Some(_) => self.pos += 1,
            }
        }
        Err(self.error(
            Span::new(start, self.src.len()),
            "Unclosed identifier literal",
        ))
    }

    fn string_prefix(&self) -> Option<StringLiteralFlavor> {
        let lower = |ahead| self.peek_at(ahead).map(|b| b.to_ascii_lowercase());
        let quote = |ahead| matches!(self.peek_at(ahead), Some(b'\'' | b'"'));
        match (lower(0)?, lower(1)) {
            (b'\'' | b'"', _) => Some(StringLiteralFlavor::Plain),
            (b'r', _) if quote(1) => Some(StringLiteralFlavor::Raw),
            (b'b', _) if quote(1) => Some(StringLiteralFlavor::Bytes),
            (b'r', Some(b'b')) | (b'b', Some(b'r')) if quote(2) => {
                Some(StringLiteralFlavor::RawBytes)
            }
            _ => None,
        }
    }

    fn scan_string_literal(&mut self, start: usize, flavor: StringLiteralFlavor) -> Result<()> {
        self.pos += flavor.prefix_len();
        let quote = self.peek().expect("prefix guaranteed a following quote");

        let triple = self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote);
        let quote_len = if triple { 3 } else { 1 };
        self.pos += quote_len;
        let content_start = self.pos;

        let content_end = self.scan_string_body(start, quote, triple, flavor)?;
        let inner = &self.src[content_start..content_end];
        let value = string::decode(inner, flavor)
            .map_err(|e| self.error(Span::new(content_start + e.offset, self.pos), e.message))?;
        let kind = if flavor.is_bytes() {
            TokenKind::BytesLiteral { value }
        } else {
            let value = String::from_utf8(value)
                .map_err(|_| self.error(Span::new(start, self.pos), "invalid string literal"))?;
            TokenKind::StringLiteral { value }
        };
        self.push(kind, start, self.pos);
        Ok(())
    }

    fn scan_string_body(
        &mut self,
        start: usize,
        quote: u8,
        triple: bool,
        flavor: StringLiteralFlavor,
    ) -> Result<usize> {
        while let Some(b) = self.peek() {
            match b {
                b'\\' => match self.escape_len() {
                    Some(len) => self.pos += len,
                    None => break,
                },
                _ if b == quote => {
                    if !triple {
                        let end = self.pos;
                        self.pos += 1;
                        return Ok(end);
                    }
                    if self.peek_at(1) == Some(quote) && self.peek_at(2) == Some(quote) {
                        let end = self.pos;
                        self.pos += 3;
                        return Ok(end);
                    }
                    self.pos += 1;
                }
                b'\n' | b'\r' if !triple => break,
                _ => self.pos += 1,
            }
        }
        let triple_quoted = if triple { "triple-quoted " } else { "" };
        Err(self.error(
            Span::new(start, self.src.len()),
            format!("Unclosed {triple_quoted}{}", flavor.noun()),
        ))
    }

    fn scan_number(&mut self, start: usize) {
        if self.at_hex_integer(self.pos) {
            self.pos += 2;
            self.take_while(|b| b.is_ascii_hexdigit());
            self.push(TokenKind::IntLiteral, start, self.pos);
            return;
        }

        let mut is_float = false;

        self.take_while(|b| b.is_ascii_digit());
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            if !self.at_hex_integer(frac_start) {
                self.take_while(|b| b.is_ascii_digit());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) && self.scan_exponent() {
            is_float = true;
        }

        let kind = if is_float {
            TokenKind::FloatLiteral {
                leading_dot: self.src[start] == b'.',
                trailing_dot: self.src[self.pos - 1] == b'.',
            }
        } else {
            TokenKind::IntLiteral
        };
        self.push(kind, start, self.pos);
    }

    fn scan_exponent(&mut self) -> bool {
        debug_assert!(matches!(self.peek(), Some(b'e' | b'E')));
        let signed = matches!(self.peek_at(1), Some(b'+' | b'-'));
        let digits = self.pos + 1 + usize::from(signed);
        if signed && self.at_hex_integer(digits) {
            return false;
        }
        let mut i = digits;
        while self.byte_at(i).is_some_and(|b| b.is_ascii_digit()) {
            i += 1;
        }
        if i == digits || (!signed && self.byte_at(i).is_some_and(ident_start)) {
            return false;
        }
        self.pos = i;
        true
    }

    fn scan_parameter(&mut self, start: usize) {
        self.pos += 1;
        let system = self.peek() == Some(b'@');
        if system {
            self.pos += 1;
        }
        let named = self.peek().is_some_and(ident_start);
        if named {
            self.take_while(ident_continue);
        }
        let kind = match (system, named) {
            (false, false) => TokenKind::AtSign,
            (true, false) => TokenKind::DoubleAt,
            (false, true) => TokenKind::NamedParameter,
            (true, true) => TokenKind::SystemVariable,
        };
        self.push(kind, start, self.pos);
    }

    fn ident_starts_at(&self, at: usize) -> bool {
        self.byte_at(at).is_some_and(ident_start)
    }

    fn scan_dollar(&mut self, start: usize) {
        let builtin = self.peek_at(1) == Some(b'$') && self.ident_starts_at(start + 2);
        self.pos += if builtin { 2 } else { 1 };
        let digits = !builtin && self.peek().is_some_and(|b| b.is_ascii_digit());
        if !digits && !self.ident_starts_at(self.pos) {
            self.push(TokenKind::Dollar, start, self.pos);
            return;
        }
        let continues: fn(u8) -> bool = if digits {
            |b| b.is_ascii_digit()
        } else {
            ident_continue
        };
        self.take_while(continues);
        self.push(TokenKind::MacroToken, start, self.pos);
    }

    fn scan_operator(&mut self, start: usize) -> Result<()> {
        let b = self.peek().unwrap();
        let two = self.peek_at(1);
        let (kind, len) = match (b, two) {
            (b'!', Some(b'=')) => (TokenKind::NotEq, 2),
            (b'<', Some(b'>'))
                if !self.after_struct_keyword() && !self.angle_fusion_loses_to_ge() =>
            {
                (TokenKind::NotEqAngle, 2)
            }
            (b'=', Some(b'>')) => (TokenKind::FatArrow, 2),
            (b'<', Some(b'=')) => (TokenKind::LtEq, 2),
            (b'>', Some(b'=')) => (TokenKind::GtEq, 2),
            (b'<', Some(b'<')) => (TokenKind::Shl, 2),
            (b'>', Some(b'>')) if !self.angle_fusion_loses_to_ge() => (TokenKind::Shr, 2),
            (b'|', Some(b'|')) => (TokenKind::ConcatOp, 2),
            (b'+', Some(b'=')) => (TokenKind::PlusEq, 2),
            (b'-', Some(b'=')) => (TokenKind::MinusEq, 2),
            (b'-', Some(b'>')) => (TokenKind::Arrow, 2),
            (b'|', Some(b'>')) => (TokenKind::PipeOperator, 2),
            (b'*', Some(b'*')) => (TokenKind::DoubleStar, 2),
            (b':', Some(b':')) => (TokenKind::DoubleColon, 2),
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
            (b':', _) => (TokenKind::Colon, 1),
            (b'!', _) => (TokenKind::Excl, 1),
            (b'\\', _) => (TokenKind::Backslash, 1),
            (b'^', _) => (TokenKind::Caret, 1),
            (b'~', _) => (TokenKind::Tilde, 1),
            _ => {
                let len = self.char_len_at(start);
                return Err(self.error(
                    Span::new(start, start + len),
                    format!("Illegal input character \"{}\"", cescape_byte(b)),
                ));
            }
        };
        self.pos += len;
        self.push(kind, start, self.pos);
        Ok(())
    }

    fn char_len_at(&self, start: usize) -> usize {
        self.text
            .get(start..)
            .and_then(|s| s.chars().next())
            .map_or(1, char::len_utf8)
    }
}

fn cescape_byte(b: u8) -> String {
    match b {
        b'\n' => "\\n".to_string(),
        b'\r' => "\\r".to_string(),
        b'\t' => "\\t".to_string(),
        b'"' => "\\\"".to_string(),
        b'\'' => "\\'".to_string(),
        b'\\' => "\\\\".to_string(),
        0x20..=0x7e => (b as char).to_string(),
        _ => format!("\\{b:03o}"),
    }
}

#[cfg(test)]
mod tests {
    use super::keyword::kw;
    use super::{TokenKind, lex, lex_deferring};
    use crate::error::{Error, Span};

    fn tokens(sql: &str) -> Vec<TokenKind> {
        lex(sql)
            .unwrap_or_else(|e| panic!("lex({sql:?}) failed: {e}"))
            .into_iter()
            .map(|mut token| {
                let source = &sql[token.span.start..token.span.end];
                match &mut token.kind {
                    TokenKind::Identifier { text, .. } | TokenKind::ScriptLabel(text)
                        if text.is_none() =>
                    {
                        *text = Some(source.into());
                    }
                    _ => {}
                }
                token.kind
            })
            .collect()
    }

    fn spans(sql: &str) -> Vec<Span> {
        lex(sql)
            .unwrap_or_else(|e| panic!("lex({sql:?}) failed: {e}"))
            .into_iter()
            .map(|t| t.span)
            .collect()
    }

    fn lex_err(sql: &str) -> Error {
        lex(sql).expect_err("expected a lex error")
    }

    fn float(v: &str) -> TokenKind {
        TokenKind::FloatLiteral {
            leading_dot: v.starts_with('.'),
            trailing_dot: v.ends_with('.'),
        }
    }

    fn ident(name: &str) -> TokenKind {
        TokenKind::Identifier {
            text: Some(name.into()),
            quoted: false,
            keyword: None,
        }
    }

    fn script_label(name: &str) -> TokenKind {
        TokenKind::ScriptLabel(Some(name.into()))
    }

    #[test]
    fn the_reservation_cannot_run_away_from_the_input() {
        let token = std::mem::size_of::<super::Token>();
        for len in [0, 1, 3, 4, 1 << 10, 1 << 20, 8 << 20, 100 << 20, usize::MAX] {
            let reserved = super::initial_token_capacity(len);
            assert!(
                reserved * token <= 8 << 20,
                "{len} bytes of input reserves {} bytes",
                reserved * token,
            );
        }
        assert!(super::initial_token_capacity(0) >= 1);
        assert!(lex("").unwrap().len() <= super::initial_token_capacity(0));
        assert_eq!(super::initial_token_capacity(4000), 1008);
        let dense = ";".repeat(4000);
        assert_eq!(lex(&dense).unwrap().len(), dense.len() + 1);
    }

    #[test]
    fn relexed_tails_reserve_only_for_the_remaining_input() {
        let prefix = "é".repeat(1 << 16);
        for suffix in ["", "SELECT 1", "SELECT 'é'"] {
            let sql = format!("{prefix}{suffix}");
            let tail = super::lex_from(&sql, prefix.len()).expect("the suffix lexes");
            assert!(
                tail.capacity() <= super::initial_token_capacity(suffix.len()),
                "{} bytes of suffix reserved {} tokens",
                suffix.len(),
                tail.capacity(),
            );
            let mut expected = lex(suffix).expect("the suffix lexes in isolation");
            for token in &mut expected {
                token.span.start += prefix.len();
                token.span.end += prefix.len();
            }
            assert_eq!(tail, expected);
        }
    }

    #[test]
    fn initial_reservation_excludes_consumed_trivia() {
        let padding = " ".repeat(1 << 18);
        for prefix in [
            padding.clone(),
            format!("/*{padding}*/"),
            format!("--{padding}\n"),
            format!("#{padding}\n"),
        ] {
            for suffix in ["", "SELECT 1", "SELECT 'é'"] {
                let sql = format!("{prefix}{suffix}");
                let tokens = lex(&sql).unwrap();
                assert!(
                    tokens.capacity() <= super::initial_token_capacity(suffix.len()),
                    "{} bytes of leading trivia reserved {} tokens for {suffix:?}",
                    prefix.len(),
                    tokens.capacity(),
                );
                let mut expected = lex(suffix).unwrap();
                for token in &mut expected {
                    token.span.start += prefix.len();
                    token.span.end += prefix.len();
                }
                assert_eq!(tokens, expected);
            }
        }
    }

    #[test]
    fn initial_reservation_excludes_the_first_token() {
        let padding = " ".repeat(1 << 18);
        for sql in [format!("'{padding}'"), format!("`{padding}`")] {
            let tokens = lex(&sql).unwrap();
            assert_eq!(tokens.len(), 2);
            assert!(tokens.capacity() <= super::initial_token_capacity(0));
            assert_eq!(tokens[0].span, Span::new(0, sql.len()));
            assert_eq!(tokens[1].span, Span::new(sql.len(), sql.len()));
        }
    }

    #[test]
    fn deferred_errors_do_not_reserve_for_the_unlexed_input() {
        let padding = " ".repeat(1 << 18);
        for sql in [
            format!("/*{padding}"),
            format!("'{padding}"),
            format!("{padding}é"),
        ] {
            let (tokens, error) = lex_deferring(&sql);
            assert!(error.is_some());
            assert_eq!(tokens.len(), 1);
            assert!(tokens.capacity() <= super::initial_token_capacity(0));
        }
    }

    #[test]
    fn deferred_lexing_matches_repeated_prefix_lexing_in_one_pass() {
        for (sql, valid_prefix) in [
            ("SELECT 1", "SELECT 1"),
            (r"SELECT '\q'", "SELECT "),
            ("SELECT `abc", "SELECT "),
            ("SELECT /* abc", "SELECT "),
            ("SELECT \u{1680}", "SELECT "),
        ] {
            let (tokens, err) = lex_deferring(sql);
            assert_eq!(tokens, lex(valid_prefix).expect("valid prefix"), "{sql:?}");
            assert_eq!(
                err.as_ref().map(ToString::to_string),
                lex(sql).err().as_ref().map(ToString::to_string),
                "{sql:?}"
            );
        }
    }

    #[test]
    fn ascii_and_unicode_whitespace_separates_tokens() {
        for ws in [
            " ", "\n", "\r", "\t", "\x08", "\x0C", "\x0B", "\u{00A0}", "\u{2000}", "\u{2001}",
            "\u{2002}", "\u{2003}", "\u{2004}", "\u{2005}", "\u{2006}", "\u{2007}", "\u{2008}",
            "\u{2009}", "\u{200A}", "\u{202F}", "\u{205F}", "\u{3000}",
        ] {
            let sql = format!("select{ws}1");
            let want = vec![
                TokenKind::Keyword(kw!("select")),
                TokenKind::IntLiteral,
                TokenKind::Eof,
            ];
            assert_eq!(tokens(&sql), want, "whitespace {ws:?} not accepted");
        }
    }

    #[test]
    fn excluded_unicode_spaces_are_not_whitespace() {
        #[rustfmt::skip]
        let cases = [("\u{1680}", "\\341"), ("\u{180E}", "\\341"), ("\u{200B}", "\\342"), ("\u{FEFF}", "\\357")];
        for (ws, byte) in cases {
            let sql = format!("select{ws}1");
            let error = lex_err(&sql);
            assert_eq!(error.kind(), crate::ErrorKind::Lex, "{ws:?}");
            assert_eq!(
                error.message(),
                format!("Syntax error: Illegal input character \"{byte}\""),
                "{ws:?} should not be whitespace",
            );
        }
    }

    #[test]
    fn nbsp_keeps_spans_byte_based() {
        let sql = "select\u{00A0}1;\u{00A0}#\u{00A0}NBSP";
        #[rustfmt::skip]
        let want = vec![TokenKind::Keyword(kw!("select")), TokenKind::IntLiteral, TokenKind::Semicolon, TokenKind::Eof];
        assert_eq!(tokens(sql), want, "{sql:?}");
        let nbsp = spans(sql);
        assert_eq!(nbsp[0], Span::new(0, 6));
        assert_eq!(nbsp[1], Span::new(8, 9));
        assert_eq!(spans("select\u{3000}1")[1], Span::new(9, 10));
    }

    #[test]
    fn a_line_comment_ends_at_a_lone_carriage_return() {
        #[rustfmt::skip]
        let want = vec![TokenKind::Keyword(kw!("select")), TokenKind::IntLiteral, TokenKind::Keyword(kw!("from")), ident("t"), TokenKind::Eof];
        for sql in ["select 1 # c\rfrom t", "select 1 -- c\rfrom t"] {
            assert_eq!(tokens(sql), want, "{sql:?}");
        }
    }

    #[test]
    fn a_backslash_before_crlf_escapes_the_whole_pair() {
        for sql in ["select 'a\\\r\nb'", "select `a\\\r\nb`"] {
            let error = lex_err(sql);
            assert_eq!(error.kind(), crate::ErrorKind::Lex, "{sql:?}");
            assert_eq!(
                error.message(),
                "Syntax error: Illegal escaped newline",
                "{sql:?}"
            );
        }
        #[rustfmt::skip]
        let want = vec![TokenKind::Keyword(kw!("select")), TokenKind::StringLiteral { value: "a\\\r\nb".into() }, TokenKind::Eof];
        assert_eq!(tokens("select r'a\\\r\nb'"), want);
    }

    #[test]
    fn a_literal_prefix_ends_the_token_before_it() {
        for (sql, at, want) in [
            ("select 1b'x'", 1, TokenKind::IntLiteral),
            ("select 1.5r'x'", 1, float("1.5")),
            ("select 1b", 2, TokenKind::AttachedAlias),
            ("a.1b'x'", 2, ident("1")),
        ] {
            assert_eq!(tokens(sql)[at], want, "{sql:?}");
        }
        for (sql, at) in [("select 1b'x'", 2), ("a.1b'x'", 3)] {
            let toks = tokens(sql);
            assert!(
                matches!(&toks[at], TokenKind::BytesLiteral { value, .. } if value == b"x"),
                "{sql:?}: {:?}",
                toks[at],
            );
        }
    }

    #[test]
    fn a_parameter_name_starts_with_a_letter_or_underscore_and_an_at_alone_is_a_token() {
        for (sql, first) in [
            ("@a1", TokenKind::NamedParameter),
            ("@_1", TokenKind::NamedParameter),
            ("@@FULL", TokenKind::SystemVariable),
            ("@@1", TokenKind::DoubleAt),
            ("@@1.a", TokenKind::DoubleAt),
            ("@@0x5", TokenKind::DoubleAt),
            ("@@1d", TokenKind::DoubleAt),
            ("@@", TokenKind::DoubleAt),
            ("@1", TokenKind::AtSign),
            ("@{a=b}", TokenKind::AtSign),
            ("@.1", TokenKind::AtSign),
            ("@", TokenKind::AtSign),
            ("@ 5", TokenKind::AtSign),
        ] {
            let toks = tokens(sql);
            assert_eq!(toks.first(), Some(&first), "{sql:?} lexed as {toks:?}");
        }
    }

    #[test]
    fn a_question_mark_before_two_colons_is_one_safe_cast_token() {
        #[rustfmt::skip]
        let cases: &[(&str, Vec<TokenKind>)] = &[
            ("1::t", vec![TokenKind::IntLiteral, TokenKind::DoubleColon, ident("t"), TokenKind::Eof]),
            ("1:::t", vec![TokenKind::IntLiteral, TokenKind::DoubleColon, TokenKind::Colon, ident("t"), TokenKind::Eof]),
            ("1: :t", vec![TokenKind::IntLiteral, TokenKind::Colon, TokenKind::Colon, ident("t"), TokenKind::Eof]),
            ("1?::t", vec![TokenKind::IntLiteral, TokenKind::SafeDoubleColon, ident("t"), TokenKind::Eof]),
            ("??::t", vec![TokenKind::PositionalParameter, TokenKind::SafeDoubleColon, ident("t"), TokenKind::Eof]),
            ("?:t", vec![TokenKind::PositionalParameter, TokenKind::Colon, ident("t"), TokenKind::Eof]),
            ("? ::t", vec![TokenKind::PositionalParameter, TokenKind::DoubleColon, ident("t"), TokenKind::Eof]),
        ];
        for (sql, want) in cases {
            assert_eq!(tokens(sql), *want, "{sql:?}");
        }
    }

    #[test]
    fn parameter_and_macro_tokens_retain_their_complete_source_spans() {
        let sql = "@named @@system $macro $$builtin $123";
        let tokens = lex(sql).unwrap();
        let expected = [
            (TokenKind::NamedParameter, "@named"),
            (TokenKind::SystemVariable, "@@system"),
            (TokenKind::MacroToken, "$macro"),
            (TokenKind::MacroToken, "$$builtin"),
            (TokenKind::MacroToken, "$123"),
        ];
        for (token, (kind, source)) in tokens.iter().zip(expected) {
            assert_eq!(token.kind, kind);
            assert_eq!(&sql[token.span.start..token.span.end], source);
        }
    }

    #[test]
    fn digit_initial_path_component_is_one_identifier() {
        for (sql, name) in [
            ("a.123", "123"),
            ("a.2daysago", "2daysago"),
            ("a.0x1f", "0x1f"),
            ("a.0xg", "0xg"),
            ("a.555_", "555_"),
            ("a.2_3", "2_3"),
            ("a.   456", "456"),
        ] {
            let want = vec![ident("a"), TokenKind::Dot, ident(name), TokenKind::Eof];
            assert_eq!(tokens(sql), want, "{sql:?}");
        }
    }

    #[test]
    fn keyword_after_a_path_dot_is_an_identifier() {
        for kw in ["all", "select", "from", "and"] {
            let sql = format!("x.{kw}");
            let want = vec![ident("x"), TokenKind::Dot, ident(kw), TokenKind::Eof];
            assert_eq!(tokens(&sql), want, "{sql:?}");
        }
    }

    #[test]
    fn a_leading_dot_is_a_float_only_off_a_path() {
        for sql in ["select .5", "1 .5", "a..5"] {
            assert!(
                tokens(sql).contains(&float(".5")),
                "{sql:?} should lex a float",
            );
        }
        for sql in ["a.5", "f(x).5", "[1][0].5", "?.5", "@p.5", "@@v.5"] {
            let toks = tokens(sql);
            assert!(
                toks.contains(&TokenKind::Dot) && toks.contains(&ident("5")),
                "{sql:?} should lex a path component, got {toks:?}",
            );
        }
    }

    #[test]
    fn dot_identifier_mode_is_one_token_wide() {
        #[rustfmt::skip]
        let cases: &[(&str, Vec<TokenKind>)] = &[
            ("select a.b 1.5", vec![TokenKind::Keyword(kw!("select")), ident("a"), TokenKind::Dot, ident("b"), float("1.5"), TokenKind::Eof]),
            ("select a.1 234abc", vec![TokenKind::Keyword(kw!("select")), ident("a"), TokenKind::Dot, ident("1"), TokenKind::IntLiteral, TokenKind::AttachedAlias, TokenKind::Eof]),
            ("select a.b.1e5", vec![TokenKind::Keyword(kw!("select")), ident("a"), TokenKind::Dot, ident("b"), TokenKind::Dot, ident("1e5"), TokenKind::Eof]),
        ];
        for (sql, want) in cases {
            assert_eq!(tokens(sql), *want, "{sql:?}");
        }
    }

    #[test]
    fn a_leading_dot_does_not_fuse_with_a_hex_integer() {
        #[rustfmt::skip]
        let cases: &[(&str, Vec<TokenKind>)] = &[
            ("select .0x1", vec![TokenKind::Keyword(kw!("select")), TokenKind::Dot, TokenKind::IntLiteral, TokenKind::Eof]),
            ("select .0x", vec![TokenKind::Keyword(kw!("select")), float(".0"), TokenKind::AttachedAlias, TokenKind::Eof]),
        ];
        for (sql, want) in cases {
            assert_eq!(tokens(sql), *want, "{sql:?}");
        }
    }

    #[test]
    fn a_nonreserved_keyword_knows_it_is_one_until_it_is_written_as_a_name() {
        #[rustfmt::skip]
        let bare = vec![TokenKind::Identifier { text: Some("options".into()), quoted: false, keyword: Some(kw!("options")) }, TokenKind::Eof];
        assert_eq!(tokens("options"), bare);
        assert_eq!(tokens("t.options")[2], ident("options"));
        #[rustfmt::skip]
        let quoted = TokenKind::Identifier { text: Some("options".into()), quoted: true, keyword: None };
        assert_eq!(tokens("`options`")[0], quoted);
    }

    #[test]
    fn illegal_character_spans_the_whole_char_but_names_one_byte() {
        #[rustfmt::skip]
        let cases = [
            ("SELECT é", "Syntax error: Illegal input character \"\\303\"", Span::new(7, 9)),
            ("SELECT 🙂", "Syntax error: Illegal input character \"\\360\"", Span::new(7, 11)),
        ];
        for (sql, expected, span) in cases {
            let error = lex_err(sql);
            assert_eq!(error.kind(), crate::ErrorKind::Lex, "{sql:?}");
            assert_eq!(error.message(), expected, "{sql:?}");
            assert_eq!(error.span(), Some(span), "{sql:?}");
            assert!(sql.is_char_boundary(span.end), "{sql:?}");
            assert_eq!(
                error.position(),
                Some(crate::Position { line: 1, column: 8 }),
                "{sql:?}"
            );
        }
    }

    #[test]
    fn the_span_handed_to_an_error_is_in_bytes() {
        let error = lex_err("SELECT `é` é");
        assert_eq!(error.kind(), crate::ErrorKind::Lex);
        assert_eq!(error.span().map(|span| span.start), Some(12), "byte offset");
        assert_eq!(
            error.position(),
            Some(crate::Position {
                line: 1,
                column: 12
            })
        );
    }

    #[test]
    fn cescape_byte_renders_every_class_absl_cescape_does() {
        #[rustfmt::skip]
        let cases = [
            (b'\n', "\\n"), (b'\r', "\\r"), (b'\t', "\\t"), (b'"', "\\\""), (b'\'', "\\'"), (b'\\', "\\\\"),
            (b' ', " "), (b'~', "~"), (b'A', "A"), (0x00, "\\000"), (0x07, "\\007"), (0x1f, "\\037"),
            (0x7f, "\\177"), (0xC3, "\\303"), (0xE2, "\\342"), (0xF0, "\\360"), (0xFF, "\\377"),
        ];
        for (byte, want) in cases {
            assert_eq!(super::cescape_byte(byte), want, "byte {byte:#04x}");
        }
    }

    #[test]
    fn a_script_label_is_a_token_at_every_lookback_the_lexer_can_see() {
        for (sql, at) in [
            ("lbl: BEGIN END", 0),
            ("SELECT 1; lbl: BEGIN END", 3),
            ("IF x THEN lbl: BEGIN END", 3),
            ("IF x THEN SELECT 1; ELSE lbl: BEGIN END", 7),
            ("SELECT CASE WHEN x THEN lbl: WHILE", 5),
        ] {
            assert_eq!(
                tokens(sql)[at],
                script_label("lbl"),
                "{sql:?} token {at} should carry the script label upstream force-emits",
            );
        }
        for head in ["BEGIN", "WHILE", "LOOP", "REPEAT", "FOR"] {
            let sql = format!("lbl: {head}");
            assert_eq!(tokens(&sql)[0], script_label("lbl"), "{sql:?}");
        }
    }

    #[test]
    fn a_lookback_the_parser_owns_leaves_the_word_alone() {
        for (sql, at) in [
            ("BEGIN lbl: BEGIN END", 1),
            ("LOOP lbl: BEGIN END", 1),
            ("WHILE x DO lbl: BEGIN END", 3),
            ("REPEAT lbl: BEGIN END", 1),
            ("@{a=1} lbl: BEGIN END", 6),
            ("EXPLAIN lbl: BEGIN END", 1),
            ("SELECT lbl: BEGIN", 1),
            ("(lbl: BEGIN", 1),
            ("a.lbl: BEGIN", 2),
        ] {
            assert!(
                matches!(tokens(sql)[at], TokenKind::Identifier { .. }),
                "{sql:?} token {at}: only the four lookbacks a token vector can see \
                 may retag on its own; every other one is the parser's to install",
            );
        }
    }

    #[test]
    fn only_a_colon_before_a_labellable_head_makes_a_label() {
        for sql in [
            "lbl: SELECT 1",
            "lbl: IF x THEN END IF",
            "lbl BEGIN END",
            "lbl:: BEGIN END",
            "lbl:",
            "`lbl`",
        ] {
            assert!(
                !tokens(sql).iter().any(|t| matches!(
                    t,
                    TokenKind::ScriptLabel(_) | TokenKind::ScriptLabelIsReservedKeyword
                )),
                "{sql:?} has no script label",
            );
        }
        assert_eq!(tokens("`a b`: BEGIN")[0], script_label("a b"));
        assert_eq!(
            tokens("`a\\`b`: BEGIN")[0],
            script_label("a`b"),
            "the raw text an error echoes is the source, escapes and all",
        );
    }

    #[test]
    fn a_reserved_keyword_label_is_its_own_error_token() {
        assert_eq!(
            tokens("select: BEGIN")[0],
            TokenKind::ScriptLabelIsReservedKeyword,
        );
        assert_eq!(
            tokens("SELECT: BEGIN")[0],
            TokenKind::ScriptLabelIsReservedKeyword,
            "the message quotes the label as written, not the canonical spelling",
        );
        assert_eq!(
            tokens("qualify: BEGIN")[0],
            TokenKind::ScriptLabelIsReservedKeyword,
            "a reservable keyword BigQuery reserves is reserved here too",
        );
        assert_eq!(
            tokens("align: BEGIN")[0],
            script_label("align"),
            "BigQuery does not reserve ALIGN, and accepts `align: BEGIN END;` (dry run 2026-08-01)",
        );
    }

    #[test]
    fn the_script_label_retag_runs_before_every_other_retag() {
        assert_eq!(
            tokens("except: BEGIN")[0],
            TokenKind::ScriptLabelIsReservedKeyword,
            "upstream force-emits the label token even where another retag claims the word",
        );
        assert_eq!(
            tokens("except all select 1")[0],
            TokenKind::ExceptInSetOp,
            "and leaves the other retags untouched where no label is in play",
        );
    }

    #[test]
    fn a_relexed_tail_never_counts_as_the_start_of_the_input() {
        let sql = "@1x: BEGIN END";
        let from = sql.find('x').expect("the alias starts the tail");
        let tail = super::lex_from(sql, from).expect("the tail lexes");
        assert!(
            matches!(tail[0].kind, TokenKind::Identifier { .. }),
            "a tail re-lexed from {from} opens no statement; the parser installs that lookback",
        );
    }
}
