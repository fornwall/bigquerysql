use super::Parser;
use super::join::JoinChain;
use super::tvf::TvfSuffix;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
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
        let start = self.expect(kw::FROM)?;
        let table = self.parse_from_contents()?;
        let span = start.to(table.span());
        Ok(FromClause { table, span })
    }

    pub(super) fn parse_from_contents(&mut self) -> Result<TableExpr> {
        self.reject_parameter_in_table_position()?;
        let first = self.parse_table_primary()?;
        let mut chain = JoinChain::new(first);
        loop {
            if self.at(TokenKind::Comma) {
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
        let mut table = self.parse_table_primary_without_postfix()?;
        let mut operators = Vec::new();
        while let Some(operator) = self.parse_postfix_table_operator()? {
            operators.push(operator);
        }
        if !operators.is_empty() {
            let (span, postfix) = postfix_operators_mut(&mut table);
            *span = span.to(self.prev_span());
            *postfix = operators;
        }
        Ok(table)
    }

    #[inline(never)]
    fn parse_postfix_table_operator(&mut self) -> Result<Option<PostfixTableOperator>> {
        if self.at(kw::MATCH_RECOGNIZE) {
            let clause = Box::new(self.parse_match_recognize_clause()?);
            return Ok(Some(PostfixTableOperator::MatchRecognize(clause)));
        }
        if self.at(kw::TABLESAMPLE) {
            let clause = Box::new(self.parse_sample_clause(false)?);
            return Ok(Some(PostfixTableOperator::Sample(clause)));
        }
        Ok(None)
    }

    fn parse_table_primary_without_postfix(&mut self) -> Result<TableExpr> {
        if self.at(TokenKind::LParen) {
            return if self.paren_opens_join() {
                self.recurse(Self::parse_parenthesized_join)
            } else {
                Ok(TableExpr::Subquery(Box::new(self.parse_table_subquery()?)))
            };
        }
        match self.kind().keyword() {
            Some(kw::UNNEST) => self.parse_unnest_table_path_expression(),
            Some(kw::LATERAL) => self.parse_lateral_operand(),
            Some(kw::GRAPH_TABLE) => self.parse_graph_table_query(),
            Some(kw::GROUP) => self.parse_group_rows_operand(),
            Some(kw::IF) => self.parse_if_tvf_operand(),
            _ => self.parse_table_name_or_literal(true),
        }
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
        if self.at(TokenKind::StringLiteral) {
            let literal = self.parse_string_literal()?;
            return self.finish_table_path(TablePathBase::StringLiteral(Box::new(literal)));
        }
        let (mut path, is_dashed) = self.parse_maybe_dashed_name()?;
        if is_dashed {
            path = self.extend_path_expression(path)?;
            self.reject_table_name_suffix(TableNameBase::DashedOrSlashed)?;
        } else {
            path = self.extend_path_expression_deferring_dot(path);
            if allow_tvf && self.at(TokenKind::LParen) {
                return Ok(TableExpr::Tvf(Box::new(
                    self.parse_tvf_call(path, TvfSuffix::AliasAndPivot)?,
                )));
            }
            self.reject_table_name_suffix(TableNameBase::Path)?;
        }
        self.finish_table_path(TablePathBase::Path(path))
    }

    #[inline(never)]
    fn parse_lateral_operand(&mut self) -> Result<TableExpr> {
        let start = self.bump();
        if self.at(TokenKind::LParen) {
            let mut subquery = self.parse_table_subquery()?;
            subquery.is_lateral = true;
            subquery.span = start.to(subquery.span);
            return Ok(TableExpr::Subquery(Box::new(subquery)));
        }
        let mut tvf = self.parse_tvf(TvfSuffix::AliasAndPivot)?;
        tvf.is_lateral = true;
        tvf.span = start.to(tvf.span);
        Ok(TableExpr::Tvf(Box::new(tvf)))
    }

    fn parse_parenthesized_join(&mut self) -> Result<TableExpr> {
        let open = self.expect(TokenKind::LParen)?;
        let mut chain = JoinChain::new(self.parse_table_primary()?);
        while self.at_join_start() {
            self.parse_join_rest(&mut chain)?;
        }
        if chain.is_single_table() || !self.at(TokenKind::RParen) {
            return Err(self.expected(kw::JOIN));
        }
        let close = self.bump();
        let join = self.finish_join_chain(chain)?;
        Ok(TableExpr::ParenthesizedJoin(Box::new(ParenthesizedJoin {
            join,
            postfix: Vec::new(),
            span: open.to(close),
        })))
    }

    fn paren_opens_join(&self) -> bool {
        self.resolve_nested_parens(
            0,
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
        if self.identifier_at(offset) {
            return true;
        }
        if self.at_nth(offset, kw::AS) {
            if !self.identifier_at(offset + 1) {
                return false;
            }
            return !self.query_continues_past_alias_at(offset + 2);
        }
        self.join_starts_at(offset) || self.at_nth(offset, [kw::TABLESAMPLE, kw::MATCH_RECOGNIZE])
    }

    fn query_continues_past_alias_at(&self, offset: usize) -> bool {
        self.lock_mode_for_at(offset)
            || self.set_operation_starts_at(offset)
            || self.at_nth(offset, [TokenKind::RParen, TokenKind::PipeOperator])
            || self.at_nth(offset, [kw::ORDER, kw::LIMIT])
    }

    fn reject_table_name_suffix(&mut self, base: TableNameBase) -> Result<()> {
        let advises = base != TableNameBase::DashedOrSlashed;
        if advises && self.at(TokenKind::LBracket) {
            return Err(self.error(
                self.span(),
                "Array element access is not allowed in the FROM clause \
                 without UNNEST; Use UNNEST(<expression>)",
            ));
        }
        if !self.eat(TokenKind::Dot) {
            return Ok(());
        }
        if advises && self.at(TokenKind::LParen) {
            return Err(self.error(
                self.span(),
                "Generalized field access is not allowed in the FROM clause \
                 without UNNEST; Use UNNEST(<expression>)",
            ));
        }
        if base == TableNameBase::Unnest {
            return Err(self.expected(TokenKind::LParen));
        }
        Err(self.unexpected())
    }

    pub(super) fn parse_table_path_expression(
        &mut self,
        base: TablePathBase,
    ) -> Result<TablePathExpression> {
        let start = base.span();
        let hint = self.parse_optional_hint()?.map(Box::new);
        let at_version = self.parse_at_version_clause()?;
        let alias = self.parse_alias_before_pivot()?;
        let with_offset = self.parse_with_offset(Self::parse_alias_before_pivot)?;
        let pivot = self.parse_pivot_or_unpivot()?;
        let after_pivot = self.span();
        let for_system_time = self.parse_optional_for_system_time()?;
        if let Some(version) = &for_system_time
            && let Some(pivot) = &pivot
        {
            let name = match **pivot {
                PivotOrUnpivot::Pivot(_) => "PIVOT",
                PivotOrUnpivot::Unpivot(_) => "UNPIVOT",
            };
            return Err(self.error(
                after_pivot,
                format!(
                    "{name} and FOR {} AS OF may not be combined",
                    version.version_type.label().replace('_', " ")
                ),
            ));
        }
        Ok(TablePathExpression {
            base,
            hint,
            at_version,
            alias,
            with_offset: with_offset.map(Box::new),
            for_system_time: for_system_time.map(Box::new),
            pivot,
            postfix: Vec::new(),
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_table_subquery(&mut self) -> Result<TableSubquery> {
        let start = self.span();
        let (mut query, _) = self.parse_parenthesized_query()?;
        let (alias, pivot) = self.parse_alias_and_pivot()?;
        query.is_pivot_input = matches!(pivot.as_deref(), Some(PivotOrUnpivot::Pivot(_)));
        Ok(TableSubquery {
            query,
            alias,
            pivot,
            postfix: Vec::new(),
            is_lateral: false,
            span: start.to(self.prev_span()),
        })
    }

    #[inline(never)]
    fn parse_group_rows_operand(&mut self) -> Result<TableExpr> {
        let start = self.bump();
        self.expect(kw::ROWS)?;
        let (alias, pivot) = self.parse_alias_and_pivot()?;
        Ok(TableExpr::GroupRows(Box::new(GroupRows {
            alias,
            pivot,
            postfix: Vec::new(),
            span: start.to(self.prev_span()),
        })))
    }

    #[inline(never)]
    fn parse_if_tvf_operand(&mut self) -> Result<TableExpr> {
        let tvf = self.parse_tvf(TvfSuffix::AliasAndPivot)?;
        Ok(TableExpr::Tvf(Box::new(tvf)))
    }
}

/// The span and the postfix operators of a table that [`Parser::parse_table_primary`] parsed.
fn postfix_operators_mut(table: &mut TableExpr) -> (&mut Span, &mut Vec<PostfixTableOperator>) {
    match table {
        TableExpr::Path(p) => (&mut p.span, &mut p.postfix),
        TableExpr::Tvf(t) => (&mut t.span, &mut t.postfix),
        TableExpr::Subquery(s) => (&mut s.span, &mut s.postfix),
        TableExpr::ParenthesizedJoin(j) => (&mut j.span, &mut j.postfix),
        TableExpr::GraphTable(g) => (&mut g.span, &mut g.postfix),
        TableExpr::GroupRows(g) => (&mut g.span, &mut g.postfix),
        TableExpr::Join(_) | TableExpr::PipeJoinLhsPlaceholder { .. } => {
            unreachable!("a bare join is not a table_primary")
        }
    }
}
