use crate::ast::{Hint, HintEntry};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use std::mem;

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
        let shard_count = self.parse_if(!self.at_hint_body(), |p| {
            p.bump();
            if !p.at(TokenKind::IntLiteral) {
                return Err(p.expected(TokenKind::IntLiteral));
            }
            Ok(Box::new(p.parse_atom()?))
        })?;
        let mut entries = Vec::new();
        if self.at_hint_body() {
            self.bump();
            self.bump();
            entries = self.comma_separated(Self::parse_hint_entry)?;
            self.expect_list_close(TokenKind::RBrace)?;
        }
        Ok(Hint {
            shard_count,
            entries,
            span: start.to(self.prev_span()),
        })
    }

    fn at_hint_body(&self) -> bool {
        self.at_pair(TokenKind::AtSign, TokenKind::LBrace)
    }

    fn parse_hint_entry(&mut self) -> Result<HintEntry> {
        let start = self.span();
        let mut qualifier = None;
        let mut name = self.parse_identifier_in_hints()?;
        if self.eat(TokenKind::Dot) {
            qualifier = Some(mem::replace(&mut name, self.parse_identifier_in_hints()?));
        } else {
            self.require_after_path(TokenKind::Eq)?;
        }
        self.expect(TokenKind::Eq)?;
        Ok(HintEntry {
            qualifier,
            name,
            value: Box::new(self.parse_expr(0)?),
            span: start.to(self.prev_span()),
        })
    }
}
