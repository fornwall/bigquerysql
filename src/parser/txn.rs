use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// Parses `BEGIN [TRANSACTION]` or `START TRANSACTION`, and the transaction modes after it.
    pub(super) fn parse_begin_statement(&mut self) -> Statement {
        let start = self.span();
        if self.eat(kw::START) {
            if !self.eat(kw::TRANSACTION) {
                self.fail_expected([kw::BATCH, kw::TRANSACTION]);
            }
        } else {
            self.bump();
            self.eat(kw::TRANSACTION);
        }
        BeginStatement {
            modes: self.parse_transaction_modes(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_set_transaction_statement(&mut self) -> Statement {
        let start = self.bump();
        self.bump();
        if self.parse_transaction_modes().is_none() {
            self.fail_expected([TokenKind::Comma, TokenKind::Eq]);
        }
        self.not_supported("SetTransactionStatement", start)
    }

    pub(super) fn parse_commit_statement(&mut self) -> Statement {
        let start = self.bump();
        self.eat(kw::TRANSACTION);
        let span = start.to(self.prev_span());
        CommitStatement { span }.into()
    }

    pub(super) fn parse_rollback_statement(&mut self) -> Statement {
        let start = self.bump();
        self.eat(kw::TRANSACTION);
        let span = start.to(self.prev_span());
        RollbackStatement { span }.into()
    }

    /// Whether the `BEGIN` at the cursor opens a block of statements rather than a transaction.
    pub(super) fn begin_opens_block(&self) -> bool {
        let is_labelled = self.at_nth(2, TokenKind::Colon)
            && self.at_nth(3, [kw::BEGIN, kw::LOOP, kw::WHILE, kw::REPEAT, kw::FOR]);
        let opens_transaction =
            self.at_nth(1, [kw::TRANSACTION, kw::READ, kw::ISOLATION]) && !is_labelled;
        !opens_transaction && !self.at_nth(1, [TokenKind::Semicolon, TokenKind::Eof])
    }

    fn parse_transaction_modes(&mut self) -> Option<TransactionModeList> {
        self.at([kw::READ, kw::ISOLATION])
            .then(|| self.comma_separated(Self::parse_transaction_mode).into())
    }

    fn parse_transaction_mode(&mut self) -> TransactionMode {
        let start = self.span();
        if self.eat(kw::READ) {
            return TransactionMode::ReadWrite {
                mode: self.expect_choice(&[
                    (kw::ONLY, ReadWriteMode::ReadOnly),
                    (kw::WRITE, ReadWriteMode::ReadWrite),
                ]),
                span: start.to(self.prev_span()),
            };
        }
        if !self.eat(kw::ISOLATION) {
            self.fail_expected([kw::READ, kw::ISOLATION]);
        }
        self.expect(kw::LEVEL);
        let mut levels = vec![self.parse_identifier()];
        if self.at_identifier() {
            levels.push(self.parse_identifier());
        }
        TransactionMode::IsolationLevel {
            levels,
            span: start.to(self.prev_span()),
        }
    }
}
