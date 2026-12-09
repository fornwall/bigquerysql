//! The parser's state, and the primitives through which productions read and consume
//! tokens.

mod recursion;
mod retokenize;
mod tokens;

pub(in crate::parser) use tokens::Tokens;

use super::query::DepthModifierWithoutOverride;
use crate::error::{Result, Span};
use crate::lexer::keyword::KeywordId;
use crate::lexer::token::{Token, TokenKind};
use std::mem::Discriminant;

/// One parse in progress: the tokens, the cursor into them and the nesting depth. The
/// grammar's productions are its methods, grouped into modules by construct.
pub(super) struct Parser<'a> {
    tokens: Tokens,
    pos: usize,
    // The kind of the token at `pos` and the keyword it is written as, if any. Productions
    // test the current token against a kind or keyword at well over a thousand places, and
    // reading these spares each test the lookup in `tokens`. Everything that moves `pos` or
    // rewrites the tokens from `pos` on calls `refresh_current`.
    current_kind: Discriminant<TokenKind>,
    current_keyword: Option<KeywordId>,
    src: &'a str,
    depth: usize,
    stack: crate::stack::StackRoom,
    positional_param_count: u32,
    /// The kind of input, such as `statement`, which messages name as in `end of statement`.
    pub(super) mode: &'static str,
    /// The token at which a statement starts without GoogleSQL's lexer knowing it.
    pub(super) statement_start_unknown_to_lexer: Option<usize>,
    /// Where a `WITH DEPTH` modifier ended without the parser overriding GoogleSQL's
    /// lookback after it, and how GoogleSQL's lexer reads a `TABLE` there.
    pub(super) depth_modifier_without_override: Option<DepthModifierWithoutOverride>,
}

impl<'a> Parser<'a> {
    pub(super) fn new(
        tokens: impl Into<Tokens>,
        src: &'a str,
        mode: &'static str,
        start: usize,
    ) -> Self {
        let tokens = tokens.into();
        let current = tokens
            .get(start)
            .map_or(&TokenKind::Eof, |token| &token.kind);
        Parser {
            current_kind: std::mem::discriminant(current),
            current_keyword: current.keyword(),
            tokens,
            pos: start,
            src,
            depth: 0,
            stack: crate::stack::StackRoom::of_this_thread(),
            positional_param_count: 0,
            mode,
            statement_start_unknown_to_lexer: None,
            depth_modifier_without_override: None,
        }
    }

    pub(super) fn into_tokens_and_position(self) -> (Tokens, usize) {
        (self.tokens, self.pos)
    }

    pub(super) fn src(&self) -> &'a str {
        self.src
    }
}

impl Parser<'_> {
    pub(super) fn mark(&self) -> usize {
        self.pos
    }

    pub(super) fn consumed_since(&self, mark: usize) -> bool {
        self.pos != mark
    }

    pub(super) fn at_first_token(&self) -> bool {
        self.pos == 0
    }

    pub(super) fn at_last_token(&self) -> bool {
        self.pos + 1 == self.tokens.len()
    }

    pub(super) fn end_of_input_span(&self) -> Span {
        Span::new(self.src.len(), self.src.len())
    }

    pub(super) fn next_positional_parameter(&mut self) -> u32 {
        self.positional_param_count += 1;
        self.positional_param_count
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn refresh_current(&mut self) {
        let kind = &self.tokens[self.pos].kind;
        self.current_kind = std::mem::discriminant(kind);
        self.current_keyword = kind.keyword();
    }

    pub(super) fn kind(&self) -> &TokenKind {
        &self.cur().kind
    }

    pub(super) fn span(&self) -> Span {
        self.cur().span
    }

    pub(super) fn text(&self, span: Span) -> &str {
        span.text(self.src)
    }

    pub(super) fn prev_span(&self) -> Span {
        match self.pos.checked_sub(1) {
            Some(consumed) => self.tokens[consumed].span,
            None => self.span(),
        }
    }

    pub(super) fn empty_span_after_prev(&self) -> Span {
        let end = self.prev_span().end;
        Span::new(end, end)
    }

    pub(super) fn at_eof(&self) -> bool {
        self.at_token(&TokenKind::Eof)
    }

    pub(super) fn bump(&mut self) -> Span {
        let span = self.tokens[self.pos].span;
        if !self.at_eof() {
            self.pos += 1;
            self.refresh_current();
        }
        span
    }

    pub(super) fn take_kind_when<T>(
        &mut self,
        extract: impl FnOnce(&mut TokenKind) -> Option<T>,
    ) -> Option<T> {
        let taken = extract(&mut self.tokens[self.pos].kind)?;
        self.bump();
        Some(taken)
    }

    fn take_kind_text(
        &mut self,
        extract: impl FnOnce(&mut TokenKind) -> Option<Option<String>>,
    ) -> Option<String> {
        let span = self.span();
        let text = self.take_kind_when(extract)?;
        Some(text.unwrap_or_else(|| self.text(span).to_string()))
    }

    pub(super) fn take_identifier(&mut self) -> Option<String> {
        self.take_kind_text(|kind| match kind {
            TokenKind::Identifier { text, .. } => Some(text.take()),
            _ => None,
        })
    }

    pub(super) fn take_int_literal(&mut self) -> Option<String> {
        self.take_kind_text(|kind| matches!(kind, TokenKind::IntLiteral).then_some(None))
    }

    pub(super) fn take_float_literal(&mut self) -> Option<String> {
        self.take_kind_text(|kind| matches!(kind, TokenKind::FloatLiteral { .. }).then_some(None))
    }

    pub(super) fn take_script_label(&mut self) -> Option<String> {
        self.take_kind_text(|kind| match kind {
            TokenKind::ScriptLabel(text) => Some(text.take()),
            _ => None,
        })
    }

    /// Whether the current token is the keyword `kw`, written as a bare word: a keyword
    /// in backquotes or after a path's `.` is an identifier.
    pub(super) fn at_keyword(&self, kw: KeywordId) -> bool {
        debug_assert_eq!(
            self.current_keyword,
            self.kind().keyword(),
            "the cursor's keyword is its token's"
        );
        self.current_keyword == Some(kw)
    }

    pub(super) fn peek_keyword(&self, offset: usize, kw: KeywordId) -> bool {
        self.peek_kind(offset)
            .is_some_and(|kind| kind.is_keyword(kw))
    }

    pub(super) fn eat_keyword(&mut self, kw: KeywordId) -> bool {
        self.eat_keyword_span(kw).is_some()
    }

    pub(super) fn eat_keyword_span(&mut self, kw: KeywordId) -> Option<Span> {
        self.at_keyword(kw).then(|| self.bump())
    }

    pub(super) fn expect_keyword(&mut self, kw: KeywordId) -> Result<Span> {
        self.eat_keyword_span(kw)
            .ok_or_else(|| self.expected_kw(kw.as_str()))
    }

    pub(super) fn at_identifier(&self) -> bool {
        matches!(self.kind(), TokenKind::Identifier { .. })
    }

    pub(super) fn peek_identifier(&self, offset: usize) -> bool {
        matches!(self.peek_kind(offset), Some(TokenKind::Identifier { .. }))
    }

    pub(super) fn at_string_literal(&self) -> bool {
        matches!(self.kind(), TokenKind::StringLiteral { .. })
    }

    pub(super) fn at_pipe_operator(&self) -> bool {
        self.at_token(&TokenKind::PipeOperator)
    }

    pub(super) fn at_lparen(&self) -> bool {
        self.at_token(&TokenKind::LParen)
    }

    pub(super) fn at_rparen(&self) -> bool {
        self.at_token(&TokenKind::RParen)
    }

    pub(super) fn at_comma(&self) -> bool {
        self.at_token(&TokenKind::Comma)
    }

    /// Whether the current token is of `want`'s kind, ignoring the kind's payload.
    pub(super) fn at_token(&self, want: &TokenKind) -> bool {
        debug_assert_eq!(
            self.current_kind,
            std::mem::discriminant(self.kind()),
            "the cursor's kind is its token's"
        );
        self.current_kind == std::mem::discriminant(want)
    }

    pub(super) fn peek_token(&self, offset: usize, want: &TokenKind) -> bool {
        self.peek_kind(offset)
            .is_some_and(|kind| std::mem::discriminant(kind) == std::mem::discriminant(want))
    }

    pub(super) fn eat_token(&mut self, want: &TokenKind) -> bool {
        self.at_token(want).then(|| self.bump()).is_some()
    }

    pub(super) fn expect_token(&mut self, want: &TokenKind) -> Result<Span> {
        if self.at_token(want) {
            Ok(self.bump())
        } else {
            Err(self.expected_token(want))
        }
    }

    pub(super) fn peek_kind(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    /// The span of the token `offset` tokens ahead, or of the end of input past it.
    pub(super) fn peek_span(&self, offset: usize) -> Span {
        self.tokens[(self.pos + offset).min(self.tokens.len() - 1)].span
    }

    pub(super) fn parse_if<T>(
        &mut self,
        present: bool,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        if !present {
            return Ok(None);
        }
        Ok(Some(parse(self)?))
    }

    /// Parses with `parse` if the current token is `kw`, which `parse` then consumes.
    pub(super) fn parse_at_keyword<T>(
        &mut self,
        kw: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        self.parse_if(self.at_keyword(kw), parse)
    }

    /// Consumes `kw` and parses what follows it with `parse`, if the current token is `kw`.
    pub(super) fn parse_after_keyword<T>(
        &mut self,
        kw: KeywordId,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<Option<T>> {
        let present = self.eat_keyword(kw);
        self.parse_if(present, parse)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prev_span_is_the_cursors_own_span_until_something_is_consumed() {
        let src = "SELECT 1";
        let tokens = crate::lexer::lex(src).expect("SELECT 1 lexes");
        let mut p = super::Parser::new(tokens, src, "statement", 0);
        assert_eq!(p.prev_span(), p.span());
        let consumed = p.bump();
        assert_eq!(p.prev_span(), consumed);
    }
}
