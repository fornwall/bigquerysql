use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};
use crate::parser::script::HeadLookback;

impl Parser<'_> {
    pub(super) fn at_block_end(&self) -> bool {
        self.at([
            kw::EXCEPTION,
            kw::END,
            kw::ELSEIF,
            kw::ELSE,
            kw::WHEN,
            kw::UNTIL,
        ])
    }

    pub(super) fn parse_begin_end_block(
        &mut self,
        start: Span,
        label: Option<Label>,
        head: HeadLookback,
    ) -> Statement {
        let statements = self.parse_statement_list(&[kw::EXCEPTION, kw::END], head);
        if !self.at([kw::END, kw::EXCEPTION]) {
            self.fail_expected([kw::END, kw::EXCEPTION]);
        }
        let handlers = self
            .at(kw::EXCEPTION)
            .then(|| self.parse_exception_handler());
        self.expect(kw::END);
        BeginEndBlock {
            label,
            statements,
            handlers,
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_exception_handler(&mut self) -> ExceptionHandlerList {
        let start = self.bump();
        let when = self.span();
        self.expect_all(&[kw::WHEN, kw::ERROR, kw::THEN]);
        let statements = self.parse_statement_list(&[kw::END], HeadLookback::Known);
        ExceptionHandlerList {
            span: start.to(statements.span),
            handler: ExceptionHandler {
                span: when.to(statements.span),
                statements,
            },
        }
    }

    /// Parses `condition THEN statements`, up to one of `ends`.
    fn parse_condition_and_statements(&mut self, ends: &[Keyword]) -> (Expr, StatementList) {
        let condition = self.parse_expr(0);
        self.expect(kw::THEN);
        let statements = self.parse_statement_list(ends, HeadLookback::Known);
        (condition, statements)
    }

    pub(super) fn parse_if_statement(&mut self) -> Statement {
        const ENDS: &[Keyword] = &[kw::ELSEIF, kw::ELSE, kw::END];
        let start = self.bump();
        let (condition, then_list) = self.parse_condition_and_statements(ENDS);
        let mut clauses = Vec::new();
        while let Some(start) = self.eat_span(kw::ELSEIF) {
            let (condition, statements) = self.parse_condition_and_statements(ENDS);
            clauses.push(ElseifClause {
                span: start.to(statements.span),
                condition,
                statements,
            });
        }
        let elseif_clauses = (!clauses.is_empty()).then(|| clauses.into());
        let else_list = self.parse_else_clause();
        self.expect_all(&[kw::END, kw::IF]);
        IfStatement {
            condition,
            then_list,
            elseif_clauses,
            else_list,
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_case_statement(&mut self) -> Statement {
        const ENDS: &[Keyword] = &[kw::WHEN, kw::ELSE, kw::END];
        let start = self.bump();
        let expr = (!self.at(kw::WHEN)).then(|| self.parse_expr(0));
        let mut clauses = Vec::new();
        while clauses.is_empty() || self.at(kw::WHEN) {
            let start = self.expect(kw::WHEN);
            let (condition, statements) = self.parse_condition_and_statements(ENDS);
            clauses.push(WhenThenClause {
                span: start.to(statements.span),
                condition,
                statements,
            });
        }
        if !self.at([kw::ELSE, kw::END]) {
            self.fail_expected([kw::ELSE, kw::END, kw::WHEN]);
        }
        let else_list = self.parse_else_clause();
        self.expect_all(&[kw::END, kw::CASE]);
        CaseStatement {
            expr,
            when_then: clauses.into(),
            else_list,
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_else_clause(&mut self) -> Option<StatementList> {
        self.eat(kw::ELSE)
            .then(|| self.parse_statement_list(&[kw::END], HeadLookback::Known))
    }

    /// Parses the statements of a loop after `DO`, `LOOP` or `REPEAT`, and the `END` or
    /// `UNTIL` after them.
    fn parse_loop_body(&mut self, end: Keyword) -> StatementList {
        self.override_lookback_behind_cursor();
        let statements = self.parse_statement_list(&[end], HeadLookback::Known);
        self.expect(end);
        statements
    }

    pub(super) fn parse_while_statement(&mut self, label: Option<Label>) -> Statement {
        let is_while = self.at(kw::WHILE);
        let start = self.bump().to_end_of(&label);
        let condition = is_while.then(|| {
            let condition = self.parse_expr(0);
            self.expect(kw::DO);
            condition
        });
        let statements = self.parse_loop_body(kw::END);
        self.expect(if is_while { kw::WHILE } else { kw::LOOP });
        WhileStatement {
            label,
            condition,
            statements,
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_repeat_statement(&mut self, label: Option<Label>) -> Statement {
        let start = self.bump().to_end_of(&label);
        let statements = self.parse_loop_body(kw::UNTIL);
        let until = self.prev_span();
        let condition = self.parse_expr(0);
        self.expect_all(&[kw::END, kw::REPEAT]);
        RepeatStatement {
            label,
            statements,
            until: UntilClause {
                span: until.to(condition.span_with_parentheses()),
                condition,
            },
            span: start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_for_in_statement(&mut self, label: Option<Label>) -> Statement {
        let start = self.bump().to_end_of(&label);
        let variable = self.parse_identifier();
        self.expect(kw::IN);
        self.reject_plain_table_behind_parens(ParenLookback::ForcesPlain);
        let (query, _) = self.parse_parenthesized_query();
        self.expect(kw::DO);
        let statements = self.parse_loop_body(kw::END);
        self.expect(kw::FOR);
        ForInStatement {
            label,
            variable,
            query,
            statements,
            span: start.to(self.prev_span()),
        }
        .into()
    }
}
