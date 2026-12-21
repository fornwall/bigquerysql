use crate::ast::{Expr, Hint, HintEntry, Identifier};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::list::ListCloser;

impl Parser<'_> {
    pub(super) fn parse_optional_hint_before_by(&mut self) -> Result<Option<Hint>> {
        let hint = self.parse_optional_hint()?;
        if hint.is_none() && !self.at(kw::BY) {
            return Err(self.expected_one_of(&["@ for hint", "BY"]));
        }
        Ok(hint)
    }

    pub(super) fn at_hint(&self) -> bool {
        self.at_hint_at(0)
    }

    pub(in crate::parser) fn at_hint_at(&self, offset: usize) -> bool {
        self.at_nth(offset, TokenKind::AtSign)
            && match self.peek_kind(offset + 1) {
                TokenKind::LBrace | TokenKind::IntLiteral => true,
                TokenKind::FloatLiteral => !self.text(self.peek_span(offset + 1)).starts_with('.'),
                _ => false,
            }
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
        if !self.at(TokenKind::IntLiteral) {
            return Err(self.expected_one_of(&["integer literal"]));
        }
        Ok(Box::new(self.parse_atom()?))
    }

    fn at_hint_body(&self) -> bool {
        self.at(TokenKind::AtSign) && self.at_nth(1, TokenKind::LBrace)
    }

    fn parse_hint_entry(&mut self) -> Result<HintEntry> {
        let (qualifier, name) = self.parse_hint_entry_name()?;
        let start = qualifier.as_ref().unwrap_or(&name).span;
        self.expect(TokenKind::Eq)?;
        let value = self.parse_expr(0)?;
        Ok(HintEntry {
            span: start.to(value.span_with_parentheses()),
            qualifier,
            name,
            value: Box::new(value),
        })
    }

    fn parse_hint_entry_name(&mut self) -> Result<(Option<Identifier>, Identifier)> {
        let first = self.parse_identifier_in_hints()?;
        if self.eat(TokenKind::Dot) {
            Ok((Some(first), self.parse_identifier_in_hints()?))
        } else if self.at(TokenKind::Eq) {
            Ok((None, first))
        } else {
            Err(self.expected_one_of(&[".", "="]))
        }
    }
}
