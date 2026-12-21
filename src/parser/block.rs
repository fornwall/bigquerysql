use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::parser::script::HeadLookback;

const BLOCK_BODY_ENDS: &[Keyword] = &[kw::EXCEPTION, kw::END];

const IF_BODY_ENDS: &[Keyword] = &[kw::ELSEIF, kw::ELSE, kw::END];

const CASE_BODY_ENDS: &[Keyword] = &[kw::WHEN, kw::ELSE, kw::END];

const END_ONLY: &[Keyword] = &[kw::END];

const UNTIL_ONLY: &[Keyword] = &[kw::UNTIL];

const BLOCK_BODY_END_WORDS: &[Keyword] = &[
    kw::EXCEPTION,
    kw::END,
    kw::ELSEIF,
    kw::ELSE,
    kw::WHEN,
    kw::UNTIL,
];

impl Parser<'_> {
    pub(super) fn at_block_end(&self) -> bool {
        BLOCK_BODY_END_WORDS.iter().any(|&kw| self.at(kw))
    }

    fn expect_end(&mut self, construct: Keyword) -> Result<Span> {
        self.expect(kw::END)?;
        self.expect(construct)
    }

    pub(super) fn parse_begin_end_block(
        &mut self,
        start: Span,
        label: Option<Label>,
        head: HeadLookback,
    ) -> Result<Statement> {
        let statements = self.parse_statement_list(BLOCK_BODY_ENDS, head)?;
        let handlers = self.parse_exception_handler()?;
        if handlers.is_none() && !self.at(kw::END) {
            return Err(self.expected_one_of(&["END", "EXCEPTION"]));
        }
        let end = self.expect(kw::END)?;
        let span = start.to(end);
        Ok(BeginEndBlock {
            label,
            statements,
            handlers,
            span,
        }
        .into())
    }

    pub(super) fn parse_labelled_begin_end_block(&mut self, label: Label) -> Result<Statement> {
        let start = label.span;
        self.expect(kw::BEGIN)?;
        self.parse_begin_end_block(start, Some(label), HeadLookback::Known)
    }

    fn parse_exception_handler(&mut self) -> Result<Option<ExceptionHandlerList>> {
        if !self.at(kw::EXCEPTION) {
            return Ok(None);
        }
        let start = self.bump();
        let when = self.expect(kw::WHEN)?;
        self.expect(kw::ERROR)?;
        self.expect(kw::THEN)?;
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Known)?;
        let span = start.to(statements.span);
        Ok(Some(ExceptionHandlerList {
            handler: ExceptionHandler {
                span: when.to(statements.span),
                statements,
            },
            span,
        }))
    }

    pub(super) fn parse_if_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let condition = self.parse_expr(0)?;
        self.expect(kw::THEN)?;
        let then_list = self.parse_statement_list(IF_BODY_ENDS, HeadLookback::Known)?;

        let mut clauses = Vec::new();
        while self.at(kw::ELSEIF) {
            let clause_start = self.bump();
            let condition = self.parse_expr(0)?;
            self.expect(kw::THEN)?;
            let statements = self.parse_statement_list(IF_BODY_ENDS, HeadLookback::Known)?;
            clauses.push(ElseifClause {
                span: clause_start.to(statements.span),
                condition,
                statements,
            });
        }
        let elseif_clauses = (!clauses.is_empty()).then(|| ElseifClauseList {
            span: super::list::list_span(&clauses, |c| c.span),
            clauses,
        });

        let else_list = self.parse_else_clause()?;
        let end = self.expect_end(kw::IF)?;

        let span = start.to(end);
        Ok(IfStatement {
            condition,
            then_list,
            elseif_clauses,
            else_list,
            span,
        }
        .into())
    }

    pub(super) fn parse_case_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let expr = if self.at(kw::WHEN) {
            None
        } else {
            Some(self.parse_expr(0)?)
        };

        let mut clauses = Vec::new();
        loop {
            let clause_start = self.expect(kw::WHEN)?;
            let condition = self.parse_expr(0)?;
            self.expect(kw::THEN)?;
            let statements = self.parse_statement_list(CASE_BODY_ENDS, HeadLookback::Known)?;
            clauses.push(WhenThenClause {
                span: clause_start.to(statements.span),
                condition,
                statements,
            });
            if !self.at(kw::WHEN) {
                break;
            }
        }
        let when_then = WhenThenClauseList {
            span: super::list::list_span(&clauses, |c| c.span),
            clauses,
        };

        let else_list = self.parse_else_clause()?;
        if else_list.is_none() && !self.at(kw::END) {
            return Err(self.expected_one_of(&["ELSE", "END", "WHEN"]));
        }
        let end = self.expect_end(kw::CASE)?;

        let span = start.to(end);
        Ok(CaseStatement {
            expr,
            when_then,
            else_list,
            span,
        }
        .into())
    }

    fn parse_else_clause(&mut self) -> Result<Option<StatementList>> {
        if !self.at(kw::ELSE) {
            return Ok(None);
        }
        self.bump();
        self.parse_statement_list(END_ONLY, HeadLookback::Known)
            .map(Some)
    }

    pub(super) fn parse_while_statement(&mut self, label: Option<Label>) -> Result<Statement> {
        let is_while = self.at(kw::WHILE);
        let head = self.bump();
        let start = label.as_ref().map_or(head, |l| l.span);
        if !is_while {
            self.override_lookback_behind_cursor();
        }

        let condition = if is_while {
            let condition = self.parse_expr(0)?;
            self.expect(kw::DO)?;
            self.override_lookback_behind_cursor();
            Some(condition)
        } else {
            None
        };
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Known)?;
        let end = self.expect_end(if is_while { kw::WHILE } else { kw::LOOP })?;

        let span = start.to(end);
        Ok(WhileStatement {
            label,
            condition,
            statements,
            span,
        }
        .into())
    }

    pub(super) fn parse_repeat_statement(&mut self, label: Option<Label>) -> Result<Statement> {
        let head = self.bump();
        self.override_lookback_behind_cursor();
        let start = label.as_ref().map_or(head, |l| l.span);
        let statements = self.parse_statement_list(UNTIL_ONLY, HeadLookback::Known)?;

        let until_start = self.expect(kw::UNTIL)?;
        let condition = self.parse_expr(0)?;
        let until = UntilClause {
            span: until_start.to(condition.span_with_parentheses()),
            condition,
        };

        let end = self.expect_end(kw::REPEAT)?;
        let span = start.to(end);
        Ok(RepeatStatement {
            label,
            statements,
            until,
            span,
        }
        .into())
    }

    pub(super) fn parse_for_in_statement(&mut self, label: Option<Label>) -> Result<Statement> {
        let head = self.bump();
        let start = label.as_ref().map_or(head, |l| l.span);
        let variable = self.parse_identifier()?;
        self.expect(kw::IN)?;
        self.reject_plain_table_behind_parens(ParenLookback::ForcesPlain)?;
        let (query, _rparen) = self.parse_parenthesized_query()?;
        self.expect(kw::DO)?;
        self.override_lookback_behind_cursor();
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Known)?;
        let end = self.expect_end(kw::FOR)?;

        let span = start.to(end);
        Ok(ForInStatement {
            label,
            variable,
            query,
            statements,
            span,
        }
        .into())
    }
}
