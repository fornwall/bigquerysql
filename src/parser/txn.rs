use super::Parser;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// Parses `BEGIN [TRANSACTION]` or `START TRANSACTION`, and the transaction modes after it.
    pub(super) fn parse_begin_statement(&mut self) -> Result<Statement> {
        let start = self.span();
        if self.eat(kw::START) {
            if !self.eat(kw::TRANSACTION) {
                return Err(self.expected([kw::BATCH, kw::TRANSACTION]));
            }
        } else {
            self.bump();
            self.eat(kw::TRANSACTION);
        }
        Ok(BeginStatement {
            modes: self.parse_transaction_modes()?,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_set_transaction_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.bump();
        let Some(modes) = self.parse_transaction_modes()? else {
            return Err(self.expected([TokenKind::Comma, TokenKind::Eq]));
        };
        Ok(SetTransactionStatement {
            span: start.to(modes.span),
            modes,
        }
        .into())
    }

    pub(super) fn parse_commit_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat(kw::TRANSACTION);
        let span = start.to(self.prev_span());
        Ok(CommitStatement { span }.into())
    }

    pub(super) fn parse_rollback_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat(kw::TRANSACTION);
        let span = start.to(self.prev_span());
        Ok(RollbackStatement { span }.into())
    }

    /// Whether the `BEGIN` at the cursor opens a block of statements rather than a transaction.
    pub(super) fn begin_opens_block(&self) -> bool {
        !self.at_nth(1, [kw::TRANSACTION, kw::READ, kw::ISOLATION])
            && !self.at_nth(1, [TokenKind::Semicolon, TokenKind::Eof])
    }

    fn parse_transaction_modes(&mut self) -> Result<Option<TransactionModeList>> {
        self.parse_at([kw::READ, kw::ISOLATION], |p| {
            let modes = p.comma_separated(Self::parse_transaction_mode)?;
            let span = list_span(&modes);
            Ok(TransactionModeList { items: modes, span })
        })
    }

    fn parse_transaction_mode(&mut self) -> Result<TransactionMode> {
        let start = self.span();
        if self.eat(kw::READ) {
            return Ok(TransactionMode::ReadWrite {
                mode: self.expect_choice(&[
                    (kw::ONLY, ReadWriteMode::ReadOnly),
                    (kw::WRITE, ReadWriteMode::ReadWrite),
                ])?,
                span: start.to(self.prev_span()),
            });
        }
        if !self.eat(kw::ISOLATION) {
            return Err(self.expected([kw::READ, kw::ISOLATION]));
        }
        self.expect(kw::LEVEL)?;
        let mut levels = vec![self.parse_identifier()?];
        if self.at_identifier() {
            levels.push(self.parse_identifier()?);
        }
        Ok(TransactionMode::IsolationLevel {
            levels,
            span: start.to(self.prev_span()),
        })
    }
}
