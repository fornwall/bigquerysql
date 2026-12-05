use super::Parser;
use super::lookahead::ParenLookback;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::parser::expected::Expectation;
use crate::parser::script::HeadLookback;

const BLOCK_BODY_ENDS: &[KeywordId] = &[kw!("exception"), kw!("end")];

const IF_BODY_ENDS: &[KeywordId] = &[kw!("elseif"), kw!("else"), kw!("end")];

const CASE_BODY_ENDS: &[KeywordId] = &[kw!("when"), kw!("else"), kw!("end")];

const END_ONLY: &[KeywordId] = &[kw!("end")];

const UNTIL_ONLY: &[KeywordId] = &[kw!("until")];

const BLOCK_END_TABLES: [&[KeywordId]; 5] = [
    BLOCK_BODY_ENDS,
    IF_BODY_ENDS,
    CASE_BODY_ENDS,
    END_ONLY,
    UNTIL_ONLY,
];

impl Parser<'_> {
    pub(super) fn at_block_end(&self) -> bool {
        BLOCK_END_TABLES
            .iter()
            .any(|ends| ends.iter().any(|&kw| self.at_word(kw)))
    }

    pub(super) fn parse_begin_end_block(
        &mut self,
        start: Span,
        label: Option<Label>,
        head: HeadLookback,
    ) -> Result<Statement> {
        let statements = self.parse_statement_list(BLOCK_BODY_ENDS, head)?;
        let handlers = self.parse_exception_handler()?;
        if handlers.is_none() && !self.at_word(kw!("end")) {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("end"),
                Expectation::Keyword("exception"),
            ]));
        }
        let end = self.expect_word(kw!("end"))?;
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
        self.expect_word(kw!("begin"))?;
        self.parse_begin_end_block(start, Some(label), HeadLookback::Installed)
    }

    fn parse_exception_handler(&mut self) -> Result<Option<ExceptionHandlerList>> {
        if !self.at_word(kw!("exception")) {
            return Ok(None);
        }
        let start = self.bump();
        let when = self.expect_word(kw!("when"))?;
        self.expect_word(kw!("error"))?;
        self.expect_word(kw!("then"))?;
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Installed)?;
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
        self.expect_word(kw!("then"))?;
        let then_list = self.parse_statement_list(IF_BODY_ENDS, HeadLookback::Installed)?;

        let mut clauses = Vec::new();
        while self.at_word(kw!("elseif")) {
            let clause_start = self.bump();
            let condition = self.parse_expr(0)?;
            self.expect_word(kw!("then"))?;
            let statements = self.parse_statement_list(IF_BODY_ENDS, HeadLookback::Installed)?;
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
        self.expect_word(kw!("end"))?;
        let end = self.expect_word(kw!("if"))?;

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
        let expr = if self.at_word(kw!("when")) {
            None
        } else {
            Some(self.parse_expr(0)?)
        };

        let mut clauses = Vec::new();
        loop {
            let clause_start = self.expect_word(kw!("when"))?;
            let condition = self.parse_expr(0)?;
            self.expect_word(kw!("then"))?;
            let statements = self.parse_statement_list(CASE_BODY_ENDS, HeadLookback::Installed)?;
            clauses.push(WhenThenClause {
                span: clause_start.to(statements.span),
                condition,
                statements,
            });
            if !self.at_word(kw!("when")) {
                break;
            }
        }
        let when_then = WhenThenClauseList {
            span: super::list::list_span(&clauses, |c| c.span),
            clauses,
        };

        let else_list = self.parse_else_clause()?;
        if else_list.is_none() && !self.at_word(kw!("end")) {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("else"),
                Expectation::Keyword("end"),
                Expectation::Keyword("when"),
            ]));
        }
        self.expect_word(kw!("end"))?;
        let end = self.expect_word(kw!("case"))?;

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
        if !self.at_word(kw!("else")) {
            return Ok(None);
        }
        self.bump();
        self.parse_statement_list(END_ONLY, HeadLookback::Installed)
            .map(Some)
    }

    pub(super) fn parse_while_statement(&mut self, label: Option<Label>) -> Result<Statement> {
        let is_while = self.at_word(kw!("while"));
        let head_at = self.mark();
        let head = self.bump();
        let start = label.as_ref().map_or(head, |l| l.span);
        if !is_while {
            self.override_lookback(head_at);
        }

        let condition = if is_while {
            let condition = self.parse_expr(0)?;
            let do_at = self.mark();
            self.expect_word(kw!("do"))?;
            self.override_lookback(do_at);
            Some(condition)
        } else {
            None
        };
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Installed)?;
        self.expect_word(kw!("end"))?;
        let end = self.expect_word(if is_while { kw!("while") } else { kw!("loop") })?;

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
        let head_at = self.mark();
        let head = self.bump();
        self.override_lookback(head_at);
        let start = label.as_ref().map_or(head, |l| l.span);
        let statements = self.parse_statement_list(UNTIL_ONLY, HeadLookback::Installed)?;

        let until_start = self.expect_word(kw!("until"))?;
        let condition = self.parse_expr(0)?;
        let until = UntilClause {
            span: until_start.to(condition.span()),
            condition,
        };

        self.expect_word(kw!("end"))?;
        let end = self.expect_word(kw!("repeat"))?;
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
        self.expect_word(kw!("in"))?;
        self.reject_plain_table_behind_parens(ParenLookback::ForcesPlain)?;
        let (query, _rparen) = self.parse_parenthesized_query()?;
        let do_at = self.mark();
        self.expect_word(kw!("do"))?;
        self.override_lookback(do_at);
        let statements = self.parse_statement_list(END_ONLY, HeadLookback::Installed)?;
        self.expect_word(kw!("end"))?;
        let end = self.expect_word(kw!("for"))?;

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
