use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_start_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.bump();
        Ok(StartBatchStatement {
            kind: self.parse_if(self.at_identifier(), Self::parse_identifier)?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_abort_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let span = start.to(self.expect(kw::BATCH)?);
        Ok(AbortBatchStatement { span }.into())
    }

    /// Parses `RUN BATCH`, or `RUN` of a script or path, which is not supported.
    pub(super) fn parse_run_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if let Some(batch) = self.eat_span(kw::BATCH) {
            let span = start.to(batch);
            return Ok(RunBatchStatement { span }.into());
        }
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal()?;
            self.parse_at(TokenKind::LParen, Self::parse_run_statement_args)?;
        } else {
            self.parse_path_expression()?;
            self.require_after_path(TokenKind::LParen)?;
            self.parse_run_statement_args()?;
        }
        Err(self.error_unprefixed(start, "RUN statement is not supported."))
    }

    fn parse_run_statement_args(&mut self) -> Result<()> {
        self.expect(TokenKind::LParen)?;
        while !self.at(TokenKind::RParen) {
            self.parse_identifier()?;
            self.expect([TokenKind::Eq, TokenKind::FatArrow])?;
            self.expect_string_literal()?;
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(())
    }
}
