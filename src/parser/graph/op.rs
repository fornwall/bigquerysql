use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::query::OrderingItemKind;
use crate::parser::tvf::TvfSuffix;

impl Parser<'_> {
    /// Parses a call from its `CALL`, for an operator that starts at `start`.
    pub(super) fn parse_graph_call_operator(&mut self, start: Span, optional: bool) -> GqlOperator {
        self.expect(kw::CALL);
        let partitioning = self.eat(kw::PER);
        let has_names = partitioning || self.at(TokenKind::LParen);
        let names = has_names.then(|| self.parse_parenthesized_identifier_list());
        if self.at(TokenKind::LBrace) || (has_names && !partitioning) {
            return GqlOperator::InlineSubqueryCall(Box::new(GqlInlineSubqueryCall {
                subquery: Box::new(self.parse_braced_graph_subquery()),
                names,
                partitioning,
                optional,
                span: start.to(self.prev_span()),
            }));
        }
        GqlOperator::NamedCall(Box::new(GqlNamedCall {
            tvf: self.parse_tvf(TvfSuffix::None),
            yield_items: self.at(kw::YIELD).then(|| self.parse_graph_yield_clause()),
            per: names,
            optional,
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_parenthesized_identifier_list(&mut self) -> IdentifierList {
        self.parenthesized(|p| p.comma_separated_until(TokenKind::RParen, Self::parse_identifier))
            .into()
    }

    fn parse_graph_yield_clause(&mut self) -> GqlYieldItemList {
        let start = self.bump();
        GqlYieldItemList {
            items: self.comma_separated(|p| {
                let start = p.span();
                GqlYieldItem {
                    name: p.parse_identifier(),
                    alias: p.parse_optional_alias_with_required_as(),
                    span: start.to(p.prev_span()),
                }
            }),
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_graph_let_operator(&mut self) -> GqlLet {
        let start = self.bump();
        GqlLet {
            defs: self
                .comma_separated(Self::parse_graph_let_variable_definition)
                .into(),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_graph_let_variable_definition(&mut self) -> GqlLetVariableDefinition {
        let name = self.parse_identifier();
        self.expect(TokenKind::Eq);
        let value = self.parse_expr(0);
        GqlLetVariableDefinition {
            span: name.span.to(value.span_with_parentheses()),
            name,
            value,
        }
    }

    pub(super) fn parse_graph_filter_operator(&mut self) -> GqlFilter {
        let start = self.bump();
        let where_clause = if self.at(kw::WHERE) {
            self.parse_where_clause()
        } else {
            let expr = self.parse_expr(0);
            WhereClause {
                span: start.to(expr.span_with_parentheses()),
                expr,
            }
        };
        GqlFilter {
            span: start.to(where_clause.span),
            where_clause,
        }
    }

    pub(super) fn parse_graph_for_operator(&mut self) -> GqlFor {
        let start = self.bump();
        GqlFor {
            name: self.parse_identifier(),
            expr: {
                self.expect(kw::IN);
                self.parse_expr(0)
            },
            with_offset: self.parse_with_offset(Self::parse_optional_alias_with_required_as),
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_graph_match_operator(&mut self) -> GqlMatch {
        let start = self.bump();
        GqlMatch {
            hint: self.parse_optional_hint().map(Box::new),
            pattern: self.parse_graph_pattern(),
            optional: false,
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_graph_with_operator(&mut self) -> Box<GqlWith> {
        let start = self.bump();
        let mut with = Box::new(GqlWith {
            select: Select::over_list(
                SelectList {
                    items: Vec::new(),
                    span: start,
                },
                start,
            ),
            span: start,
        });
        let select_start = self.span();
        with.select.distinct = self.parse_graph_all_or_distinct();
        with.select.hint = self.parse_optional_hint();
        self.parse_graph_select_items(&mut with.select, select_start);
        with.span = start.to(self.prev_span());
        with
    }

    pub(super) fn parse_graph_return_operator(&mut self) -> GqlOperator {
        let start = self.bump();
        let mut ret = Box::new(GqlReturn {
            select: Select::over_list(
                SelectList {
                    items: Vec::new(),
                    span: start,
                },
                start,
            ),
            order_by_and_page: None,
            span: start,
        });
        let select_start = self.span();
        ret.select.hint = self.parse_optional_hint();
        ret.select.distinct = self.parse_graph_all_or_distinct();
        self.parse_graph_select_items(&mut ret.select, select_start);
        ret.order_by_and_page = self.parse_graph_order_by_and_page();
        ret.span = start.to(self.prev_span());
        GqlOperator::Return(ret)
    }

    /// Parses an optional `ALL` or `DISTINCT`, and returns whether it is `DISTINCT`.
    fn parse_graph_all_or_distinct(&mut self) -> bool {
        self.eat_choice(&[(kw::ALL, false), (kw::DISTINCT, true)]) == Some(true)
    }

    /// Parses the items and the `GROUP BY` of a `RETURN` or `WITH` into `select`, which starts
    /// at `start`.
    fn parse_graph_select_items(&mut self, select: &mut Select, start: Span) {
        select.select_list = self.comma_separated(Self::parse_graph_return_item).into();
        select.group_by = self
            .at(kw::GROUP)
            .then(|| self.parse_group_by_or_all_clause());
        select.span = start.to(self.prev_span());
    }

    fn parse_graph_return_item(&mut self) -> SelectColumn {
        if self.at(TokenKind::Star) {
            return SelectColumn::Star(Star { span: self.bump() });
        }
        let (expr, alias, span) = self.parse_aliased_expr(true);
        SelectColumn::Expr {
            expr,
            alias,
            order: None,
            span,
        }
    }

    fn parse_graph_order_by_and_page(&mut self) -> Option<GqlOrderByAndPage> {
        // The span starts right after the items if there is no `ORDER BY`.
        let after_items = self.empty_span_after_prev();
        let order_by = self
            .at(kw::ORDER)
            .then(|| self.parse_order_by_clause_of(false, OrderingItemKind::Graph));
        let page = self.parse_graph_page();
        if order_by.is_none() && page.is_none() {
            return None;
        }
        let start = order_by
            .as_ref()
            .map_or(after_items, |order_by| order_by.span);
        Some(GqlOrderByAndPage {
            order_by,
            page,
            span: start.to(self.prev_span()),
        })
    }

    #[inline(never)]
    pub(super) fn parse_graph_page(&mut self) -> Option<GqlPage> {
        if !self.at([kw::OFFSET, kw::SKIP, kw::LIMIT]) {
            return None;
        }
        let start = self.span();
        Some(GqlPage {
            offset: self.at([kw::OFFSET, kw::SKIP]).then(|| {
                let start = self.bump();
                GqlPageOffset {
                    value: self.parse_possibly_cast_int_literal_or_parameter(),
                    span: start.to(self.prev_span()),
                }
            }),
            limit: self.at(kw::LIMIT).then(|| {
                let start = self.bump();
                GqlPageLimit {
                    value: self.parse_possibly_cast_int_literal_or_parameter(),
                    span: start.to(self.prev_span()),
                }
            }),
            span: start.to(self.prev_span()),
        })
    }
}
