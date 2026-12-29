use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    /// Parses a `GROUP BY` clause, or `GROUP BY ALL`.
    pub(super) fn parse_group_by_or_all_clause(&mut self) -> GroupBy {
        let (start, hint, _) = self.parse_group_by_preamble(false);
        let kind = if let Some(span) = self.eat_span(kw::ALL) {
            GroupByKind::All(GroupByAll { span })
        } else {
            GroupByKind::Items(self.comma_separated(|p| p.parse_grouping_item(false)))
        };
        GroupBy {
            hint,
            and_order_by: false,
            kind,
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_group_by_clause(&mut self) -> GroupBy {
        let (start, hint, _) = self.parse_group_by_preamble(false);
        GroupBy {
            hint,
            and_order_by: false,
            kind: GroupByKind::Items(self.comma_separated(|p| p.parse_grouping_item(false))),
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_group_by_clause_in_pipe(&mut self) -> GroupBy {
        let (start, hint, and_order_by) = self.parse_group_by_preamble(true);
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| p.parse_grouping_item(true),
            |p| p.at_expression_start() || p.at([kw::ROLLUP, kw::CUBE]),
        );
        GroupBy {
            hint,
            and_order_by,
            kind: GroupByKind::Items(items),
            span: start.to(self.prev_span()),
        }
    }

    /// Parses `GROUP BY`, or in a pipe `GROUP [AND ORDER] BY`, and the hint after `GROUP`.
    fn parse_group_by_preamble(&mut self, in_pipe: bool) -> (Span, Option<Hint>, bool) {
        let start = self.expect(kw::GROUP);
        let hint = self.parse_optional_hint();
        let and_order = in_pipe && self.eat(kw::AND);
        if and_order {
            self.expect(kw::ORDER);
        }
        if !self.eat(kw::BY) {
            let mut expected = vec!["BY"];
            if in_pipe && !and_order {
                expected.push("AND");
            }
            if hint.is_none() && !and_order {
                expected.push("@ for hint");
            }
            self.fail_expected_one_of(&expected);
        }
        (start, hint, and_order)
    }

    fn parse_grouping_item(&mut self, in_pipe: bool) -> GroupingItem {
        if let Some((kind, span)) = self.parse_grouping_item_base() {
            return GroupingItem {
                kind,
                alias: None,
                order: None,
                span,
            };
        }
        let expr = self.parse_expr(0);
        let (alias, order) = if in_pipe {
            let alias = self.parse_optional_alias();
            (alias, self.parse_grouping_item_order(true))
        } else {
            (None, None)
        };
        let span = expr
            .span_with_parentheses()
            .to_end_of(&alias)
            .to_end_of(&order);
        GroupingItem {
            kind: GroupingItemKind::Expr(expr),
            alias,
            order,
            span,
        }
    }

    fn parse_grouping_item_base(&mut self) -> Option<(GroupingItemKind, Span)> {
        if let Some(span) = self.eat_pair(TokenKind::LParen, TokenKind::RParen) {
            return Some((GroupingItemKind::Empty, span));
        }
        if let Some(node) = self.parse_rollup_or_cube() {
            let span = node.span;
            return Some((GroupingItemKind::RollupOrCube(node), span));
        }
        let start = self.eat_pair(kw::GROUPING, kw::SETS)?;
        let (sets, parens) = self.comma_list_in_parens(Self::parse_grouping_set);
        let span = start.to(parens);
        let sets = GroupingItemKind::GroupingSets(GroupingSetList { items: sets, span });
        Some((sets, span))
    }

    fn parse_grouping_set(&mut self) -> GroupingSet {
        let start = self.span();
        let empty = self.eat_pair(TokenKind::LParen, TokenKind::RParen);
        let kind = if empty.is_some() {
            GroupingSetKind::Empty
        } else if let Some(node) = self.parse_rollup_or_cube() {
            GroupingSetKind::RollupOrCube(node)
        } else {
            GroupingSetKind::Expr(self.parse_expr(0))
        };
        GroupingSet {
            kind,
            span: start.to(self.prev_span()),
        }
    }

    fn parse_rollup_or_cube(&mut self) -> Option<RollupOrCube> {
        let start = self.span();
        let kind = self.eat_choice(&[
            (kw::ROLLUP, RollupOrCubeKind::Rollup),
            (kw::CUBE, RollupOrCubeKind::Cube),
        ])?;
        let (exprs, parens) = self.comma_list_in_parens(|p| p.parse_expr(0));
        Some(RollupOrCube {
            kind,
            exprs,
            span: start.to(parens),
        })
    }

    pub(super) fn parse_grouping_item_order(
        &mut self,
        bare_null_order: bool,
    ) -> Option<GroupingItemOrder> {
        let start = self.span();
        let direction = self.eat_choice(&[
            (kw::ASC, OrderingDirection::Asc),
            (kw::DESC, OrderingDirection::Desc),
        ]);
        if direction.is_none() && !(bare_null_order && self.at(kw::NULLS)) {
            return None;
        }
        Some(GroupingItemOrder {
            direction: direction.unwrap_or(OrderingDirection::Unspecified),
            null_order: self.at(kw::NULLS).then(|| self.parse_null_order()),
            span: start.to(self.prev_span()),
        })
    }
}
