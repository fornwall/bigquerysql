use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_describe_statement(&mut self) -> Result<Statement> {
        let start = self.bump();

        let kind = self.parse_if(self.at_describe_object_kind(), Self::parse_identifier)?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let from = self.parse_from_path_expression()?;

        let span = start.to(self.prev_span());
        let stmt = DescribeStatement {
            kind,
            name,
            from,
            span,
        }
        .into();
        self.reject_statement_pipe_suffix(stmt)
    }

    fn at_describe_object_kind(&self) -> bool {
        self.at_identifier()
            && matches!(
                self.peek_kind(1),
                Some(TokenKind::Identifier { .. } | TokenKind::Slash)
            )
    }

    pub(super) fn parse_show_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let target = self.parse_show_target()?;
        let from = self.parse_from_path_expression()?;

        let like = if self.eat_reserved(kw!("like")) {
            Some(self.expect_string_literal()?)
        } else {
            None
        };

        let span = start.to(self.prev_span());
        let stmt = ShowStatement {
            target,
            from,
            like,
            span,
        }
        .into();
        self.reject_statement_pipe_suffix(stmt)
    }

    fn parse_show_target(&mut self) -> Result<Identifier> {
        if self.at_unreserved(kw!("materialized")) && self.peek_unreserved(1, kw!("views")) {
            let start = self.bump();
            let end = self.bump();
            return Ok(Identifier {
                name: "MATERIALIZED VIEWS".to_string(),
                span: start.to(end),
            });
        }
        self.parse_identifier()
    }

    fn parse_from_path_expression(&mut self) -> Result<Option<PathExpression>> {
        if !self.eat_reserved(kw!("from")) {
            return Ok(None);
        }
        Ok(Some(self.parse_maybe_dashed_path_expression()?))
    }
}
