use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_describe_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let has_kind =
            self.at_identifier() && (self.identifier_at(1) || self.at_nth(1, TokenKind::Slash));
        let statement = DescribeStatement {
            kind: self.parse_if(has_kind, Self::parse_identifier)?,
            name: self.parse_maybe_dashed_path_expression()?,
            from: self.parse_after(kw::FROM, Self::parse_maybe_dashed_path_expression)?,
            span: start.to(self.prev_span()),
        };
        self.reject_statement_pipe_suffix(statement.into())
    }

    pub(super) fn parse_show_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let statement = ShowStatement {
            target: match self.eat_pair(kw::MATERIALIZED, kw::VIEWS) {
                Some(span) => Identifier {
                    name: "MATERIALIZED VIEWS".to_string(),
                    span,
                },
                None => self.parse_identifier()?,
            },
            from: self.parse_after(kw::FROM, Self::parse_maybe_dashed_path_expression)?,
            like: self.parse_after(kw::LIKE, Self::expect_string_literal)?,
            span: start.to(self.prev_span()),
        };
        self.reject_statement_pipe_suffix(statement.into())
    }
}
