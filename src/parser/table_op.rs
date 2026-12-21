use super::Parser;
use super::dml::WithOffsetSite;
use super::expr::ExprEntry;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::list::ListCloser;

#[derive(Default)]
pub(super) struct OperandTail {
    pub alias: Option<Alias>,
    pub with_offset: Option<Box<WithOffset>>,
    pub pivot: Option<Box<PivotOrUnpivot>>,
    pub end: Option<Span>,
}

pub(super) enum WithOffsetSupport {
    Allowed,
    Forbidden,
}

impl Parser<'_> {
    fn at_kw_for(&self) -> bool {
        self.at(kw::FOR) && !self.lock_mode_for_at(0)
    }

    pub(super) fn lock_mode_for_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::FOR) && self.at_nth(offset + 1, kw::UPDATE)
    }

    pub(super) fn parse_operand_alias_and_pivot(
        &mut self,
        with_offset: WithOffsetSupport,
    ) -> Result<OperandTail> {
        let alias = if self.at_pivot_or_unpivot() {
            None
        } else {
            self.parse_optional_alias()?
        };
        let with_offset = if matches!(with_offset, WithOffsetSupport::Allowed) {
            self.parse_with_offset_of(WithOffsetSite::TablePath)?
                .map(Box::new)
        } else {
            None
        };
        let pivot = self
            .parse_if(
                self.at_pivot_or_unpivot_word(),
                Self::parse_pivot_or_unpivot,
            )?
            .map(Box::new);
        let end = pivot
            .as_ref()
            .map(|p| p.span())
            .or_else(|| with_offset.as_ref().map(|o| o.span))
            .or_else(|| alias.as_ref().map(|a| a.span));
        Ok(OperandTail {
            alias,
            with_offset,
            pivot,
            end,
        })
    }

    #[inline(never)]
    pub(super) fn parse_sample_clause(&mut self) -> Result<SampleClause> {
        self.parse_sample_clause_of(false)
    }

    pub(super) fn parse_sample_clause_of(&mut self, graph: bool) -> Result<SampleClause> {
        let start = self.expect(kw::TABLESAMPLE)?;
        let method = self.parse_identifier()?;
        self.expect(TokenKind::LParen)?;
        let size = self.parse_sample_size()?;
        let close = self.expect(TokenKind::RParen)?;

        let suffix = self.parse_if(self.at(kw::REPEATABLE) || self.at(kw::WITH), |p| {
            p.parse_sample_suffix(graph)
        })?;

        let span = start.to(close).to_end_of(&suffix);
        Ok(SampleClause {
            method,
            size,
            suffix,
            span,
        })
    }

    fn parse_sample_size(&mut self) -> Result<SampleSize> {
        let value = self.parse_sample_value(true)?;
        let start = value.span_with_parentheses();

        let (unit, mut end) = if self.at(kw::ROWS) {
            (SampleUnit::Rows, self.bump())
        } else if self.at(kw::PERCENT) {
            (SampleUnit::Percent, self.bump())
        } else {
            return Err(self.expected_one_of(&["PERCENT", "ROWS"]));
        };

        let partition_by = self.parse_optional_partition_by_no_hint()?;
        if let Some(partition_by) = &partition_by {
            end = partition_by.span;
        }

        Ok(SampleSize {
            value,
            unit,
            partition_by,
            span: start.to(end),
        })
    }

    fn parse_sample_suffix(&mut self, graph: bool) -> Result<SampleSuffix> {
        if self.at(kw::REPEATABLE) {
            let r = self.parse_repeatable_clause()?;
            return Ok(SampleSuffix {
                span: r.span,
                with_weight: None,
                repeatable: Some(r),
            });
        }

        let start = self.expect(kw::WITH)?;
        let weight = self.expect(kw::WEIGHT)?;

        let at_repeatable = self.at(kw::REPEATABLE) && self.at_nth(1, TokenKind::LParen);
        let alias = if at_repeatable {
            None
        } else if graph {
            self.parse_optional_alias_with_required_as()?
        } else {
            self.parse_optional_alias()?
        };
        let repeatable = self.parse_at_keyword(kw::REPEATABLE, Self::parse_repeatable_clause)?;

        let span = start.to(weight).to_end_of(&alias).to_end_of(&repeatable);
        Ok(SampleSuffix {
            with_weight: Some(WithWeight { alias, span }),
            repeatable,
            span,
        })
    }

    fn parse_repeatable_clause(&mut self) -> Result<RepeatableClause> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;
        let value = self.parse_sample_value(false)?;
        let close = self.expect(TokenKind::RParen)?;
        Ok(RepeatableClause {
            value,
            span: start.to(close),
        })
    }

    fn parse_sample_value(&mut self, allow_float: bool) -> Result<Expr> {
        if allow_float && matches!(self.kind(), TokenKind::FloatLiteral) {
            return self.parse_atom();
        }
        self.parse_possibly_cast_int_literal_or_parameter()
    }

    pub(super) fn parse_at_system_time(
        &mut self,
        pivot: Option<&PivotOrUnpivot>,
    ) -> Result<Option<ForVersionClause>> {
        if !self.at_kw_for() {
            return Ok(None);
        }
        let start = self.bump();
        if self.eat(kw::SYSTEM) {
            self.expect(kw::TIME)?;
        } else if !self.eat(kw::SYSTEM_TIME) {
            return Err(self.expected_one_of(&["SYSTEM_TIME", "SYSTEM"]));
        }
        self.expect(kw::AS)?;
        self.expect(kw::OF)?;
        let expr = self.parse_expr(0)?;
        if let Some(p) = pivot {
            let name = match p {
                PivotOrUnpivot::Pivot(_) => "PIVOT",
                PivotOrUnpivot::Unpivot(_) => "UNPIVOT",
            };
            return Err(self.error(
                start,
                format!("{name} and FOR SYSTEM TIME AS OF may not be combined"),
            ));
        }
        Ok(Some(ForVersionClause {
            span: start.to(expr.span_with_parentheses()),
            expr,
        }))
    }

    pub(super) fn at_pivot_or_unpivot(&self) -> bool {
        (self.at(kw::PIVOT) && self.at_nth(1, TokenKind::LParen))
            || (self.at(kw::UNPIVOT)
                && (self.at_nth(1, TokenKind::LParen)
                    || self.at_nth(1, kw::INCLUDE)
                    || self.at_nth(1, kw::EXCLUDE)))
    }

    fn at_pivot_or_unpivot_word(&self) -> bool {
        self.at(kw::PIVOT) || self.at(kw::UNPIVOT)
    }

    fn parse_pivot_or_unpivot(&mut self) -> Result<PivotOrUnpivot> {
        if self.at(kw::PIVOT) {
            Ok(PivotOrUnpivot::Pivot(self.parse_pivot_clause()?))
        } else {
            Ok(PivotOrUnpivot::Unpivot(self.parse_unpivot_clause()?))
        }
    }

    pub(super) fn parse_pivot_clause(&mut self) -> Result<PivotClause> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;

        let exprs = self.comma_separated(|p| {
            let (expr, alias, span) = p.parse_aliased_expr(false)?;
            Ok(PivotExpression { expr, alias, span })
        })?;
        let exprs_span = list_span(&exprs, |e| e.span);

        if !self.at_kw_for() {
            return Err(self.expected_one_of(&[",", "FOR"]));
        }
        self.bump();
        let for_expr = self.parse_expr_entering(
            ExprEntry::SuppressTopLevelIn,
            super::expr::binding_power::COMPARISON,
        )?;

        if !self.eat(kw::IN) {
            return Err(self.unexpected());
        }
        if !self.eat(TokenKind::LParen) {
            return Err(self.expected_one_of(&["@ for hint", "UNNEST", "("]));
        }
        let values = self.comma_separated(|p| {
            let (expr, alias, span) = p.parse_aliased_expr(false)?;
            Ok(PivotValue { expr, alias, span })
        })?;
        let values_span = list_span(&values, |v| v.span);
        self.expect_list_close(ListCloser::Paren)?;
        let end = self.expect(TokenKind::RParen)?;

        let alias = self.parse_optional_alias()?;
        let end = end.to_end_of(&alias);

        Ok(PivotClause {
            exprs,
            exprs_span,
            for_expr,
            values,
            values_span,
            alias,
            span: start.to(end),
        })
    }

    pub(super) fn parse_unpivot_clause(&mut self) -> Result<UnpivotClause> {
        let start = self.bump();

        let null_filter = if self.eat(kw::INCLUDE) {
            self.expect(kw::NULLS)?;
            UnpivotNullFilter::Include
        } else if self.eat(kw::EXCLUDE) {
            self.expect(kw::NULLS)?;
            UnpivotNullFilter::Exclude
        } else {
            UnpivotNullFilter::Unspecified
        };

        self.expect(TokenKind::LParen)?;
        let (value_columns, _) = self.parse_unpivot_column_list()?;

        if !self.at_kw_for() {
            return Err(self.expected(kw::FOR));
        }
        self.bump();
        let for_expr = self.parse_path_expression()?;

        if !self.eat(kw::IN) {
            return Err(self.expected_one_of(&[".", "IN"]));
        }
        let (in_items, in_items_span) = self.comma_list_in_parens(Self::parse_unpivot_in_item)?;
        let end = self.expect(TokenKind::RParen)?;

        let alias = self.parse_optional_alias()?;
        let end = end.to_end_of(&alias);

        Ok(UnpivotClause {
            null_filter,
            value_columns,
            for_expr,
            in_items,
            in_items_span,
            alias,
            span: start.to(end),
        })
    }

    fn parse_unpivot_column_list(&mut self) -> Result<(UnpivotColumnList, Span)> {
        if self.at(TokenKind::LParen) {
            let open = self.bump();
            let columns = self.comma_separated(Self::parse_unpivot_column)?;
            let span = list_span(&columns, Expr::span_with_parentheses);
            let close = self.expect(TokenKind::RParen)?;
            Ok((UnpivotColumnList { columns, span }, open.to(close)))
        } else {
            let path = self.parse_path_expression()?;
            let span = path.span;
            Ok((
                UnpivotColumnList {
                    columns: vec![Expr::Path(path)],
                    span,
                },
                span,
            ))
        }
    }

    fn parse_unpivot_column(&mut self) -> Result<Expr> {
        if self.at(TokenKind::DoubleStar) {
            return self.parse_unpack_expression();
        }
        Ok(Expr::Path(self.parse_path_expression()?))
    }

    fn parse_unpivot_in_item(&mut self) -> Result<UnpivotInItem> {
        if self.at(TokenKind::DoubleStar) {
            let unpack = self.parse_unpack_expression()?;
            let span = unpack.span_with_parentheses();
            return Ok(UnpivotInItem {
                columns: UnpivotColumnList {
                    columns: vec![unpack],
                    span,
                },
                label: None,
                span,
            });
        }
        let (columns, span) = self.parse_unpivot_column_list()?;

        let as_span = self.eat_span(kw::AS);
        let at_literal = matches!(
            self.kind(),
            TokenKind::StringLiteral | TokenKind::IntLiteral
        );
        let label = if as_span.is_some() || at_literal {
            let value = self.parse_unpivot_label_value()?;
            let span = value.span_with_parentheses();
            let span = as_span.map_or(span, |a| a.to(span));
            Some(UnpivotInItemLabel { value, span })
        } else {
            None
        };
        let span = span.to_end_of(&label);
        Ok(UnpivotInItem {
            columns,
            label,
            span,
        })
    }

    fn parse_unpivot_label_value(&mut self) -> Result<Expr> {
        match self.kind() {
            TokenKind::StringLiteral | TokenKind::IntLiteral => self.parse_atom(),
            _ => Err(self.expected_one_of(&["integer literal", "string literal"])),
        }
    }
}
