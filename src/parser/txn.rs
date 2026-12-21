use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_begin_statement(&mut self) -> Result<Statement> {
        let is_start = self.at(kw::START);
        let start_span = self.span();
        let mut end = self.bump();

        if is_start {
            if !self.at(kw::TRANSACTION) {
                return Err(self.expected_one_of(&["BATCH", "TRANSACTION"]));
            }
            end = self.bump();
        } else if self.at(kw::TRANSACTION) {
            end = self.bump();
        }

        let modes = self.parse_transaction_modes()?;
        if let Some(list) = &modes {
            end = list.span;
        }
        let span = start_span.to(end);
        Ok(BeginStatement { modes, span }.into())
    }

    pub(super) fn parse_set_transaction_statement(&mut self) -> Result<Statement> {
        let start_span = self.bump();
        self.bump();
        let Some(modes) = self.parse_transaction_modes()? else {
            return Err(self.expected_one_of(&[",", "="]));
        };
        let span = start_span.to(modes.span);
        Ok(SetTransactionStatement { modes, span }.into())
    }

    pub(super) fn parse_commit_statement(&mut self) -> Result<Statement> {
        let span = self.parse_head_with_opt_transaction();
        Ok(CommitStatement { span }.into())
    }

    pub(super) fn parse_rollback_statement(&mut self) -> Result<Statement> {
        let span = self.parse_head_with_opt_transaction();
        Ok(RollbackStatement { span }.into())
    }

    fn parse_head_with_opt_transaction(&mut self) -> Span {
        let mut span = self.bump();
        if self.at(kw::TRANSACTION) {
            span = span.to(self.bump());
        }
        span
    }

    fn at_transaction_mode_start(&self) -> bool {
        self.at(kw::READ) || self.at(kw::ISOLATION)
    }

    pub(super) fn begin_opens_block(&self) -> bool {
        !self.at_nth(1, kw::TRANSACTION)
            && !self.at_nth(1, kw::READ)
            && !self.at_nth(1, kw::ISOLATION)
            && !matches!(self.peek_kind(1), TokenKind::Semicolon | TokenKind::Eof)
    }

    fn parse_transaction_modes(&mut self) -> Result<Option<TransactionModeList>> {
        if !self.at_transaction_mode_start() {
            return Ok(None);
        }
        let modes = self.comma_separated(Self::parse_transaction_mode)?;
        let span = list_span(&modes, TransactionMode::span);
        Ok(Some(TransactionModeList { modes, span }))
    }

    fn parse_transaction_mode(&mut self) -> Result<TransactionMode> {
        if let Some(start) = self.eat_span(kw::READ) {
            let (mode, end) = if self.at(kw::ONLY) {
                (ReadWriteMode::ReadOnly, self.bump())
            } else if self.at(kw::WRITE) {
                (ReadWriteMode::ReadWrite, self.bump())
            } else {
                return Err(self.expected_one_of(&["ONLY", "WRITE"]));
            };
            Ok(TransactionMode::ReadWrite {
                mode,
                span: start.to(end),
            })
        } else if let Some(start) = self.eat_span(kw::ISOLATION) {
            self.expect(kw::LEVEL)?;
            let id1 = self.parse_identifier()?;
            let mut span = start.to(id1.span);
            let mut levels = vec![id1];
            if self.at_identifier() {
                let id2 = self.parse_identifier()?;
                span = span.to(id2.span);
                levels.push(id2);
            }
            Ok(TransactionMode::IsolationLevel { levels, span })
        } else {
            Err(self.expected_one_of(&["READ", "ISOLATION"]))
        }
    }
}
