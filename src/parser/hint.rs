use crate::ast::{Expr, Hint, HintEntry, Identifier};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    pub(super) fn parse_optional_hint_before_by(&mut self) -> Result<Option<Hint>> {
        let hint = self.parse_optional_hint()?;
        if hint.is_none() && !self.at_reserved(kw!("by")) {
            return Err(self.expected_one_of(&[Expectation::Hint, Expectation::Keyword("by")]));
        }
        Ok(hint)
    }

    pub(super) fn at_hint(&self) -> bool {
        self.at_hint_at(0)
    }

    pub(in crate::parser) fn at_hint_at(&self, offset: usize) -> bool {
        self.peek_token(offset, &TokenKind::AtSign)
            && crate::lexer::opens_hint(self.peek_kind(offset + 1))
    }

    pub(super) fn parse_optional_hint(&mut self) -> Result<Option<Hint>> {
        self.parse_if(self.at_hint(), Self::parse_hint)
    }

    fn parse_hint(&mut self) -> Result<Hint> {
        let start = self.span();
        let shard_count = if self.at_hint_body() {
            None
        } else {
            Some(self.parse_hint_shard_count()?)
        };
        let entries = if self.at_hint_body() {
            self.bump();
            self.bump();
            let entries = self.comma_separated(Self::parse_hint_entry)?;
            self.expect_list_close(ListCloser::Brace)?;
            entries
        } else {
            Vec::new()
        };
        Ok(Hint {
            shard_count,
            entries,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_hint_shard_count(&mut self) -> Result<Box<Expr>> {
        self.bump();
        let span = self.span();
        let Some(text) = self.take_int_literal() else {
            return Err(self.expected_one_of(&[Expectation::Text("integer literal")]));
        };
        Ok(Box::new(Expr::IntLiteral { text, span }))
    }

    fn at_hint_body(&self) -> bool {
        self.at_token(&TokenKind::AtSign) && self.peek_token(1, &TokenKind::LBrace)
    }

    fn parse_hint_entry(&mut self) -> Result<HintEntry> {
        let (qualifier, name) = self.parse_hint_entry_name()?;
        let start = qualifier.as_ref().unwrap_or(&name).span;
        self.expect_token(&TokenKind::Eq)?;
        let value = self.parse_expr(0)?;
        Ok(HintEntry {
            span: start.to(value.span()),
            qualifier,
            name,
            value: Box::new(value),
        })
    }

    fn parse_hint_entry_name(&mut self) -> Result<(Option<Identifier>, Identifier)> {
        let first = self.parse_identifier_in_hints()?;
        if self.eat_token(&TokenKind::Dot) {
            Ok((Some(first), self.parse_identifier_in_hints()?))
        } else if self.at_token(&TokenKind::Eq) {
            Ok((None, first))
        } else {
            Err(self.expected_dot_or(Expectation::Token("=")))
        }
    }
}
