use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_start_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let mut span = start.to(self.bump());
        let kind = if self.at_identifier() {
            let id = self.parse_identifier()?;
            span = span.to(id.span);
            Some(id)
        } else {
            None
        };
        Ok(StartBatchStatement { kind, span }.into())
    }

    pub(super) fn parse_abort_batch_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let span = start.to(self.expect_unreserved(kw!("batch"))?);
        Ok(AbortBatchStatement { span }.into())
    }

    pub(super) fn parse_run_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if self.at_unreserved(kw!("batch")) {
            let span = start.to(self.bump());
            return Ok(RunBatchStatement { span }.into());
        }
        self.parse_run_script_statement(start)
    }

    fn parse_run_script_statement(&mut self, run: Span) -> Result<Statement> {
        if self.at_string_literal() {
            self.parse_string_literal()?;
            if self.at_lparen() {
                self.parse_run_statement_args()?;
            }
        } else {
            self.parse_path_expression()?;
            if !self.at_lparen() {
                return Err(self.expected_dot_or(Expectation::Token("(")));
            }
            self.parse_run_statement_args()?;
        }
        Err(self.error_unprefixed(run, "RUN statement is not supported."))
    }

    fn parse_run_statement_args(&mut self) -> Result<()> {
        self.expect_token(&TokenKind::LParen)?;
        while !self.at_rparen() {
            self.parse_identifier()?;
            if !matches!(self.kind(), TokenKind::Eq | TokenKind::FatArrow) {
                return Err(
                    self.expected_one_of(&[Expectation::Token("=>"), Expectation::Token("=")])
                );
            }
            self.bump();
            self.expect_string_literal()?;
            if !self.eat_token(&TokenKind::Comma) {
                break;
            }
        }
        self.expect_token(&TokenKind::RParen)?;
        Ok(())
    }
}
