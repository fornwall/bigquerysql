use super::Parser;
use super::expr::ExprContext;
use super::expr::binding_power;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// Whether the cursor is at a `FOR` other than that of `FOR UPDATE`.
    fn at_for(&self) -> bool {
        self.at(kw::FOR) && !self.lock_mode_for_at(0)
    }

    pub(super) fn lock_mode_for_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::FOR) && self.at_nth(offset + 1, kw::UPDATE)
    }

    pub(super) fn parse_alias_and_pivot(&mut self) -> (Option<Alias>, Option<Box<PivotOrUnpivot>>) {
        (
            self.parse_alias_before_pivot(),
            self.parse_pivot_or_unpivot(),
        )
    }

    /// Parses an optional alias, which `PIVOT (` or `UNPIVOT (` is not.
    pub(super) fn parse_alias_before_pivot(&mut self) -> Option<Alias> {
        if self.at_pivot_or_unpivot() {
            return None;
        }
        self.parse_optional_alias()
    }

    pub(super) fn parse_pivot_or_unpivot(&mut self) -> Option<Box<PivotOrUnpivot>> {
        match self.kind().keyword() {
            Some(kw::PIVOT) => Some(Box::new(PivotOrUnpivot::Pivot(self.parse_pivot_clause()))),
            Some(kw::UNPIVOT) => {
                let clause = self.parse_unpivot_clause();
                Some(Box::new(PivotOrUnpivot::Unpivot(clause)))
            }
            _ => None,
        }
    }

    /// Parses a `TABLESAMPLE` clause. In a graph query, the alias of its `WITH WEIGHT`
    /// needs `AS`.
    #[inline(never)]
    pub(super) fn parse_sample_clause(&mut self, in_graph: bool) -> SampleClause {
        let start = self.expect(kw::TABLESAMPLE);
        SampleClause {
            method: self.parse_identifier(),
            size: self.parenthesized(Self::parse_sample_size).0,
            suffix: self
                .at([kw::REPEATABLE, kw::WITH])
                .then(|| self.parse_sample_suffix(in_graph)),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_sample_size(&mut self) -> SampleSize {
        let start = self.span();
        SampleSize {
            value: if self.at(TokenKind::FloatLiteral) {
                self.parse_atom()
            } else {
                self.parse_possibly_cast_int_literal_or_parameter()
            },
            unit: self.expect_choice(&[
                (kw::PERCENT, SampleUnit::Percent),
                (kw::ROWS, SampleUnit::Rows),
            ]),
            partition_by: self.parse_optional_partition_by_without_hint(),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_sample_suffix(&mut self, in_graph: bool) -> SampleSuffix {
        let start = self.span();
        let has_weight = self.eat(kw::WITH);
        let mut alias = None;
        if has_weight {
            self.expect(kw::WEIGHT);
            if in_graph {
                alias = self.parse_optional_alias_with_required_as();
            } else if !self.at_pair(kw::REPEATABLE, TokenKind::LParen) {
                alias = self.parse_optional_alias();
            }
        }
        let repeatable = self.at(kw::REPEATABLE).then(|| {
            let start = self.bump();
            let (value, parens) =
                self.parenthesized(Self::parse_possibly_cast_int_literal_or_parameter);
            RepeatableClause {
                value,
                span: start.to(parens),
            }
        });
        let span = start.to(self.prev_span());
        SampleSuffix {
            with_weight: has_weight.then_some(WithWeight { alias, span }),
            repeatable,
            span,
        }
    }

    /// Parses the optional `FOR SYSTEM_TIME AS OF`, or the like, of a table.
    pub(super) fn parse_optional_for_system_time(&mut self) -> Option<ForVersionClause> {
        if !self.at_for() {
            return None;
        }
        let start = self.bump();
        let version_type = if self.eat_all(&[kw::SYSTEM, kw::TIME]) {
            VersionType::SystemTime
        } else if let Some(version_type) = self.eat_choice(&[
            (kw::SYSTEM_TIME, VersionType::SystemTime),
            (kw::TIMESTAMP, VersionType::Timestamp),
            (kw::VERSION, VersionType::Version),
        ]) {
            version_type
        } else {
            self.fail_expected([kw::SYSTEM, kw::SYSTEM_TIME, kw::TIMESTAMP, kw::VERSION]);
            VersionType::SystemTime
        };
        self.expect_all(&[kw::AS, kw::OF]);
        Some(ForVersionClause {
            version_type,
            expr: self.parse_expr(0),
            span: start.to(self.prev_span()),
        })
    }

    /// Parses an optional `AT (name => value, ...)`.
    pub(super) fn parse_at_version_clause(&mut self) -> Option<AtVersionClause> {
        self.at(kw::AT).then(|| {
            let start = self.bump();
            let (_, parens) = self.comma_list_in_parens(|p| {
                p.parse_identifier();
                p.expect(TokenKind::FatArrow);
                p.parse_expr(0)
            });
            AtVersionClause {
                span: start.to(parens),
            }
        })
    }

    pub(super) fn at_pivot_or_unpivot(&self) -> bool {
        self.at_pair([kw::PIVOT, kw::UNPIVOT], TokenKind::LParen)
            || self.at_pair(kw::UNPIVOT, [kw::INCLUDE, kw::EXCLUDE])
    }

    pub(super) fn parse_pivot_clause(&mut self) -> PivotClause {
        let start = self.bump();
        self.expect(TokenKind::LParen);
        let exprs = self.comma_separated(|p| {
            let (expr, alias, span) = p.parse_aliased_expr(false);
            PivotExpression { expr, alias, span }
        });
        if !self.at_for() {
            self.fail_expected_one_of(&[",", "FOR"]);
        }
        self.bump();
        let for_expr =
            self.parse_expr_in(ExprContext::SuppressTopLevelIn, binding_power::COMPARISON);
        if !self.eat(kw::IN) {
            self.fail_unexpected();
        }
        if !self.at(TokenKind::LParen) {
            self.fail_expected_one_of(&["@ for hint", "UNNEST", "("]);
        }
        let (values, _) = self.comma_list_in_parens(|p| {
            let (expr, alias, span) = p.parse_aliased_expr(false);
            PivotValue { expr, alias, span }
        });
        self.expect(TokenKind::RParen);
        PivotClause {
            exprs: exprs.into(),
            for_expr,
            values: values.into(),
            alias: self.parse_optional_alias(),
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_unpivot_clause(&mut self) -> UnpivotClause {
        let start = self.bump();
        let null_filter = self.eat_choice(&[
            (kw::INCLUDE, UnpivotNullFilter::Include),
            (kw::EXCLUDE, UnpivotNullFilter::Exclude),
        ]);
        if null_filter.is_some() {
            self.expect(kw::NULLS);
        }
        self.expect(TokenKind::LParen);
        let value_columns = self.parse_unpivot_column_list();
        if !self.at_for() {
            self.fail_expected(kw::FOR);
        }
        self.bump();
        let for_expr = self.parse_path_expression();
        self.expect_after_path(kw::IN);
        let in_items = self
            .comma_list_in_parens(Self::parse_unpivot_in_item)
            .into();
        self.expect(TokenKind::RParen);
        UnpivotClause {
            null_filter: null_filter.unwrap_or(UnpivotNullFilter::Unspecified),
            value_columns,
            for_expr,
            in_items,
            alias: self.parse_optional_alias(),
            span: start.to(self.prev_span()),
        }
    }

    /// Parses one column, or several in parentheses, which the span leaves out.
    fn parse_unpivot_column_list(&mut self) -> UnpivotColumnList {
        if self.at(TokenKind::LParen) {
            let (columns, _) =
                self.parenthesized(|p| p.comma_separated(Self::parse_unpivot_column));
            return columns.into();
        }
        vec![Expr::Path(self.parse_path_expression())].into()
    }

    fn parse_unpivot_column(&mut self) -> Expr {
        if self.at(TokenKind::DoubleStar) {
            return self.parse_unpack_expression();
        }
        Expr::Path(self.parse_path_expression())
    }

    fn parse_unpivot_in_item(&mut self) -> UnpivotInItem {
        const LABEL: [TokenKind; 2] = [TokenKind::IntLiteral, TokenKind::StringLiteral];
        let start = self.span();
        if self.at(TokenKind::DoubleStar) {
            let unpack = self.parse_unpack_expression();
            let span = unpack.span_with_parentheses();
            return UnpivotInItem {
                columns: vec![unpack].into(),
                label: None,
                span,
            };
        }
        let columns = self.parse_unpivot_column_list();
        let label_start = self.span();
        let has_label = self.eat(kw::AS) || self.at(LABEL);
        let label = has_label.then(|| {
            if !self.at(LABEL) {
                self.fail_expected(LABEL);
            }
            UnpivotInItemLabel {
                value: self.parse_atom(),
                span: label_start.to(self.prev_span()),
            }
        });
        UnpivotInItem {
            columns,
            label,
            span: start.to(self.prev_span()),
        }
    }
}
