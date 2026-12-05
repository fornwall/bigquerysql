use super::Parser;
use super::expected::Expectation;
use super::join::JoinChain;
use super::path::LeadingName;
use super::table_op::WithOffsetSupport;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{id, kw};
use crate::lexer::token::TokenKind;
use std::ops::ControlFlow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableNameBase {
    Path,
    Unnest,
    DashedOrSlashed,
}

impl Parser<'_> {
    pub(super) fn parse_from_clause(&mut self) -> Result<FromClause> {
        let start = self.expect_reserved(kw!("from"))?;
        let table = self.parse_from_contents()?;
        let span = start.to(table.span());
        Ok(FromClause { table, span })
    }

    pub(super) fn parse_from_contents(&mut self) -> Result<TableExpr> {
        self.reject_parameter_in_table_position()?;
        let first = self.parse_table_primary()?;
        let mut chain = JoinChain::new(first);
        loop {
            if self.at_comma() {
                let comma = self.bump();
                let right = self.parse_table_primary()?;
                self.push_comma_join(&mut chain, comma, right)?;
            } else if self.at_join_start() {
                self.parse_join_rest(&mut chain)?;
            } else {
                break;
            }
        }
        self.finish_join_chain(chain)
    }

    fn reject_parameter_in_table_position(&self) -> Result<()> {
        let span = self.span();
        let (sigil_len, message) = match self.kind() {
            TokenKind::PositionalParameter | TokenKind::NamedParameter => (1, "Query parameters"),
            TokenKind::SystemVariable | TokenKind::DoubleAt => (2, "System variables"),
            TokenKind::AtSign if !self.at_hint() => (1, "Query parameters"),
            _ => return Ok(()),
        };
        Err(self.error_unprefixed(
            Span::new(span.start, span.start + sigil_len),
            format!("{message} cannot be used in place of table names"),
        ))
    }

    pub(super) fn parse_table_primary(&mut self) -> Result<TableExpr> {
        let mut table = self.parse_table_primary_base()?;

        let mut postfix = Vec::new();
        while let Some(operator) = self.parse_postfix_table_operator()? {
            postfix.push(operator);
        }
        if let Some(end) = postfix.last().map(PostfixTableOperator::span) {
            let (span, slot) = postfix_slot(&mut table);
            *span = span.to(end);
            *slot = postfix;
        }

        Ok(table)
    }

    #[inline(never)]
    fn parse_postfix_table_operator(&mut self) -> Result<Option<PostfixTableOperator>> {
        if self.at_match_recognize() {
            return Ok(Some(PostfixTableOperator::MatchRecognize(Box::new(
                self.parse_match_recognize_clause()?,
            ))));
        }
        if self.at_reserved(kw!("tablesample")) {
            return Ok(Some(PostfixTableOperator::Sample(Box::new(
                self.parse_sample_clause()?,
            ))));
        }
        Ok(None)
    }

    fn parse_table_primary_base(&mut self) -> Result<TableExpr> {
        if self.at_lparen() {
            return if self.paren_opens_join(0) {
                self.parse_parenthesized_join()
            } else {
                Ok(TableExpr::Subquery(Box::new(self.parse_table_subquery()?)))
            };
        }
        if self.at_reserved(kw!("unnest")) {
            return self.parse_unnest_table_path_expression();
        }
        if self.at_reserved(kw!("lateral")) {
            return self.parse_lateral_operand();
        }
        if self.at_reserved(kw!("graph_table")) {
            return self.parse_graph_table_query();
        }
        if self.at_reserved(kw!("group")) {
            return self.parse_group_rows_operand();
        }

        if self.at_reserved(kw!("if")) {
            return self.parse_if_tvf_operand();
        }

        self.parse_table_name_or_literal(true)
    }

    pub(super) fn parse_unnest_table_path_expression(&mut self) -> Result<TableExpr> {
        let unnest = self.parse_unnest_expression()?;
        self.reject_table_name_suffix(TableNameBase::Unnest)?;
        self.finish_table_path(TablePathBase::Unnest(Box::new(unnest)))
    }

    fn finish_table_path(&mut self, base: TablePathBase) -> Result<TableExpr> {
        Ok(TableExpr::Path(Box::new(
            self.parse_table_path_expression(base)?,
        )))
    }

    pub(super) fn parse_table_name_or_literal(&mut self, allow_tvf: bool) -> Result<TableExpr> {
        if self.at_string_literal() {
            let literal = self.parse_string_literal()?;
            return self.finish_table_path(TablePathBase::StringLiteral(Box::new(literal)));
        }
        let path = match self.parse_leading_name()? {
            LeadingName::Plain(first) => {
                let path = self.continue_path_expression_deferring_dot(first);
                if allow_tvf && self.at_lparen() {
                    return Ok(TableExpr::Tvf(Box::new(self.parse_tvf(path)?)));
                }
                self.reject_table_name_suffix(TableNameBase::Path)?;
                path
            }
            LeadingName::Dashed(names) => {
                let path = self.finish_dashed_path_expression(names)?;
                self.reject_table_name_suffix(TableNameBase::DashedOrSlashed)?;
                path
            }
        };
        self.finish_table_path(TablePathBase::Path(path))
    }

    #[inline(never)]
    fn parse_lateral_operand(&mut self) -> Result<TableExpr> {
        let start = self.bump();
        if self.at_lparen() {
            let mut subquery = self.parse_table_subquery()?;
            subquery.is_lateral = true;
            subquery.span = start.to(subquery.span);
            return Ok(TableExpr::Subquery(Box::new(subquery)));
        }
        let mut tvf = self.parse_table_primary_tvf()?;
        tvf.is_lateral = true;
        tvf.span = start.to(tvf.span);
        Ok(TableExpr::Tvf(Box::new(tvf)))
    }

    fn parse_parenthesized_join(&mut self) -> Result<TableExpr> {
        self.recurse(Self::parse_parenthesized_join_at)
    }

    fn parse_parenthesized_join_at(&mut self) -> Result<TableExpr> {
        let open = self.expect_token(&TokenKind::LParen)?;
        let first = self.parse_table_primary()?;
        if !self.at_join_start() {
            return Err(self.expected_kw("join"));
        }
        let mut chain = JoinChain::new(first);
        while self.at_join_start() {
            self.parse_join_rest(&mut chain)?;
        }
        if !self.at_rparen() {
            return Err(self.expected_kw("join"));
        }
        let close = self.bump();
        let join = self.finish_join_chain(chain)?;
        Ok(TableExpr::ParenthesizedJoin(Box::new(ParenthesizedJoin {
            join,
            postfix: Vec::new(),
            span: open.to(close),
        })))
    }

    fn paren_opens_join(&self, offset: usize) -> bool {
        self.resolve_nested_parens(
            offset,
            |inner| !(self.peek_query_head(inner) || self.at_table_clause_open(inner)),
            |opens_join, after_group| {
                if opens_join {
                    return ControlFlow::Break(true);
                }
                ControlFlow::Continue(self.operand_reading_committed_at(after_group))
            },
        )
    }

    fn operand_reading_committed_at(&self, offset: usize) -> bool {
        if self.peek_identifier(offset) {
            return true;
        }
        if self.peek_reserved(offset, kw!("as")) {
            if !self.peek_identifier(offset + 1) {
                return false;
            }
            return !self.query_continues_past_alias_at(offset + 2);
        }
        self.join_starts_at(offset)
            || self.peek_reserved(offset, kw!("tablesample"))
            || self.peek_reserved(offset, kw!("match_recognize"))
    }

    fn query_continues_past_alias_at(&self, offset: usize) -> bool {
        self.lock_mode_for_at(offset)
            || self.set_operation_starts_at(offset)
            || matches!(
                self.peek_kind(offset),
                Some(
                    TokenKind::RParen
                        | TokenKind::PipeOperator
                        | TokenKind::Keyword(id::ORDER | id::LIMIT)
                )
            )
    }

    fn reject_table_name_suffix(&mut self, base: TableNameBase) -> Result<()> {
        let advises = base != TableNameBase::DashedOrSlashed;
        if advises && self.at_token(&TokenKind::LBracket) {
            return Err(self.error(
                self.span(),
                "Array element access is not allowed in the FROM clause \
                 without UNNEST; Use UNNEST(<expression>)",
            ));
        }
        if !self.eat_token(&TokenKind::Dot) {
            return Ok(());
        }
        if advises && self.at_lparen() {
            return Err(self.error(
                self.span(),
                "Generalized field access is not allowed in the FROM clause \
                 without UNNEST; Use UNNEST(<expression>)",
            ));
        }
        if base == TableNameBase::Unnest {
            return Err(self.expected_one_of(&[Expectation::Token("(")]));
        }
        Err(self.unexpected())
    }

    pub(super) fn parse_table_path_expression(
        &mut self,
        base: TablePathBase,
    ) -> Result<TablePathExpression> {
        let hint = self.parse_optional_hint()?.map(Box::new);
        let tail = self.parse_operand_alias_and_pivot(WithOffsetSupport::Allowed)?;
        let for_system_time = self
            .parse_at_system_time(tail.pivot.as_deref())?
            .map(Box::new);

        let span = base
            .span()
            .to_end_of(&hint)
            .to_opt(tail.end)
            .to_end_of(&for_system_time);
        Ok(TablePathExpression {
            base,
            hint,
            alias: tail.alias,
            with_offset: tail.with_offset,
            for_system_time,
            pivot: tail.pivot,
            postfix: Vec::new(),
            span,
        })
    }

    pub(super) fn parse_table_subquery(&mut self) -> Result<TableSubquery> {
        let open = self.span();
        let (mut query, rparen) = self.parse_parenthesized_query()?;

        let tail = self.parse_operand_alias_and_pivot(WithOffsetSupport::Forbidden)?;
        query.is_pivot_input = matches!(tail.pivot.as_deref(), Some(PivotOrUnpivot::Pivot(_)));

        Ok(TableSubquery {
            query,
            alias: tail.alias,
            pivot: tail.pivot,
            postfix: Vec::new(),
            is_lateral: false,
            span: open.to(rparen).to_opt(tail.end),
        })
    }

    #[inline(never)]
    fn parse_group_rows_operand(&mut self) -> Result<TableExpr> {
        let start = self.expect_reserved(kw!("group"))?;
        let end = self.expect_reserved(kw!("rows"))?;
        let tail = self.parse_operand_alias_and_pivot(WithOffsetSupport::Forbidden)?;
        Ok(TableExpr::GroupRows(Box::new(GroupRows {
            alias: tail.alias,
            pivot: tail.pivot,
            postfix: Vec::new(),
            span: start.to(end).to_opt(tail.end),
        })))
    }

    #[inline(never)]
    fn parse_if_tvf_operand(&mut self) -> Result<TableExpr> {
        Ok(TableExpr::Tvf(Box::new(self.parse_table_primary_tvf()?)))
    }
}

fn postfix_slot(table: &mut TableExpr) -> (&mut Span, &mut Vec<PostfixTableOperator>) {
    match table {
        TableExpr::Path(p) => (&mut p.span, &mut p.postfix),
        TableExpr::Tvf(t) => (&mut t.span, &mut t.postfix),
        TableExpr::Subquery(s) => (&mut s.span, &mut s.postfix),
        TableExpr::ParenthesizedJoin(j) => (&mut j.span, &mut j.postfix),
        TableExpr::GraphTable(g) => (&mut g.span, &mut g.postfix),
        TableExpr::GroupRows(g) => (&mut g.span, &mut g.postfix),
        TableExpr::Join(_) | TableExpr::PipeJoinLhsPlaceholder(_) => {
            unreachable!("a bare join is not a table_primary")
        }
    }
}
