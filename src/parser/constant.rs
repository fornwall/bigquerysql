use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_create_constant_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;

        if !self.eat_token(&TokenKind::Eq) {
            return Err(self.expected_dot_or(Expectation::Token("=")));
        }

        let value = self.parse_expr(0)?;

        let span = start.to(value.span());
        Ok(CreateConstantStatement {
            name,
            value,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }
}
