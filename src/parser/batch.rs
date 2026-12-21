use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_start_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let batch = self.bump();
        let kind = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        Ok(StartBatchStatement {
            span: start.to(batch).to_end_of(&kind),
            kind,
        }
        .into())
    }

    pub(super) fn parse_abort_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let span = start.to(self.expect(kw::BATCH)?);
        Ok(AbortBatchStatement { span }.into())
    }

    pub(super) fn parse_run_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.at(kw::BATCH) {
            let span = start.to(self.bump());
            return Ok(RunBatchStatement { span }.into());
        }
        self.parse_run_script_statement(start)
    }

    fn parse_run_script_statement(&mut self, run: Span) -> Result<Statement> {
        if self.at(TokenKind::StringLiteral) {
            self.parse_string_literal()?;
            if self.at(TokenKind::LParen) {
                self.parse_run_statement_args()?;
            }
        } else {
            self.parse_path_expression()?;
            if !self.at(TokenKind::LParen) {
                return Err(self.expected_one_of(&[".", "("]));
            }
            self.parse_run_statement_args()?;
        }
        Err(self.error_unprefixed(run, "RUN statement is not supported."))
    }

    fn parse_run_statement_args(&mut self) -> Result<()> {
        self.expect(TokenKind::LParen)?;
        while !self.at(TokenKind::RParen) {
            self.parse_identifier()?;
            if !matches!(self.kind(), TokenKind::Eq | TokenKind::FatArrow) {
                return Err(self.expected_one_of(&["=>", "="]));
            }
            self.bump();
            self.expect_string_literal()?;
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(())
    }
}
