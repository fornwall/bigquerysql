use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

pub(super) enum GroupByAllSupport {
    Allowed,
    Forbidden,
}

impl Parser<'_> {
    pub(super) fn parse_group_by_clause(&mut self, all: GroupByAllSupport) -> Result<GroupBy> {
        let (start, hint, _) = self.parse_group_by_preamble(false)?;
        if matches!(all, GroupByAllSupport::Allowed) && self.at_reserved(kw!("all")) {
            let all_span = self.bump();
            return Ok(GroupBy {
                hint,
                and_order_by: false,
                kind: GroupByKind::All(GroupByAll { span: all_span }),
                span: start.to(all_span),
            });
        }
        let items = self.comma_separated(|p| p.parse_grouping_item(false))?;
        let span = start.to(list_span(&items, |i| i.span));
        Ok(GroupBy {
            hint,
            and_order_by: false,
            kind: GroupByKind::Items(items),
            span,
        })
    }

    pub(super) fn parse_group_by_clause_in_pipe(&mut self) -> Result<GroupBy> {
        let (start, hint, and_order_by) = self.parse_group_by_preamble(true)?;
        let (items, trailing_comma) = self.comma_separated_with_trailing_comma(
            |p| p.parse_grouping_item(true),
            Self::at_grouping_item_start,
        )?;
        let span = start
            .to(list_span(&items, |i| i.span))
            .to_opt(trailing_comma);
        Ok(GroupBy {
            hint,
            and_order_by,
            kind: GroupByKind::Items(items),
            span,
        })
    }

    fn parse_group_by_preamble(&mut self, in_pipe: bool) -> Result<(Span, Option<Hint>, bool)> {
        let start = self.expect_reserved(kw!("group"))?;
        let hint = self.parse_optional_hint()?;

        let and_order = if in_pipe && self.at_reserved(kw!("and")) {
            let and_span = self.bump();
            self.expect_reserved(kw!("order"))?;
            Some(and_span)
        } else {
            None
        };

        if !self.eat_reserved(kw!("by")) {
            return Err(self.expected_group_by_continuation(
                in_pipe,
                hint.is_some(),
                and_order.is_some(),
            ));
        }
        Ok((start, hint, and_order.is_some()))
    }

    fn expected_group_by_continuation(
        &self,
        in_pipe: bool,
        after_hint: bool,
        after_and_order: bool,
    ) -> Error {
        let mut expected = Vec::with_capacity(3);
        if !after_hint && !after_and_order {
            expected.push(Expectation::Hint);
        }
        if in_pipe && !after_and_order {
            expected.push(Expectation::Keyword("and"));
        }
        expected.push(Expectation::Keyword("by"));
        self.expected_one_of(&expected)
    }

    fn parse_grouping_item(&mut self, in_pipe: bool) -> Result<GroupingItem> {
        if let Some((kind, span)) = self.parse_grouping_item_base()? {
            return Ok(GroupingItem {
                kind,
                alias: None,
                order: None,
                span,
            });
        }
        let expr = self.parse_expr(0)?;
        let (alias, order) = if in_pipe {
            let alias = self.parse_optional_alias()?;
            (alias, self.parse_grouping_item_order(true)?)
        } else {
            (None, None)
        };
        let span = expr.span().to_end_of(&alias).to_end_of(&order);
        Ok(GroupingItem {
            kind: GroupingItemKind::Expr(expr),
            alias,
            order,
            span,
        })
    }

    fn parse_grouping_item_base(&mut self) -> Result<Option<(GroupingItemKind, Span)>> {
        if let Some(empty) = self.parse_empty_grouping_set() {
            return Ok(Some((GroupingItemKind::Empty, empty)));
        }
        if let Some(node) = self.parse_rollup_or_cube()? {
            let span = node.span;
            return Ok(Some((GroupingItemKind::RollupOrCube(node), span)));
        }
        if self.at_reserved(kw!("grouping")) && self.peek_unreserved(1, kw!("sets")) {
            let start = self.bump();
            self.bump();
            let (sets, parens) = self.comma_list_in_parens(Self::parse_grouping_set)?;
            let span = start.to(parens);
            return Ok(Some((
                GroupingItemKind::GroupingSets(GroupingSetList { sets, span }),
                span,
            )));
        }
        Ok(None)
    }

    fn parse_grouping_set(&mut self) -> Result<GroupingSet> {
        if let Some(span) = self.parse_empty_grouping_set() {
            return Ok(GroupingSet {
                kind: GroupingSetKind::Empty,
                span,
            });
        }
        if let Some(node) = self.parse_rollup_or_cube()? {
            let span = node.span;
            return Ok(GroupingSet {
                kind: GroupingSetKind::RollupOrCube(node),
                span,
            });
        }
        let expr = self.parse_expr(0)?;
        Ok(GroupingSet {
            span: expr.span(),
            kind: GroupingSetKind::Expr(expr),
        })
    }

    fn parse_empty_grouping_set(&mut self) -> Option<Span> {
        if self.at_lparen() && self.peek_token(1, &TokenKind::RParen) {
            let start = self.bump();
            return Some(start.to(self.bump()));
        }
        None
    }

    fn parse_rollup_or_cube(&mut self) -> Result<Option<RollupOrCube>> {
        let kind = if self.at_reserved(kw!("rollup")) {
            RollupOrCubeKind::Rollup
        } else if self.at_reserved(kw!("cube")) {
            RollupOrCubeKind::Cube
        } else {
            return Ok(None);
        };
        let start = self.bump();
        let (exprs, parens) = self.comma_list_in_parens(|p| p.parse_expr(0))?;
        Ok(Some(RollupOrCube {
            kind,
            exprs,
            span: start.to(parens),
        }))
    }

    pub(super) fn parse_grouping_item_order(
        &mut self,
        bare_null_order: bool,
    ) -> Result<Option<GroupingItemOrder>> {
        let direction = if self.at_reserved(kw!("asc")) {
            OrderingDirection::Asc
        } else if self.at_reserved(kw!("desc")) {
            OrderingDirection::Desc
        } else {
            if !(bare_null_order && self.at_reserved(kw!("nulls"))) {
                return Ok(None);
            }
            let null_order = self.parse_null_order()?;
            return Ok(Some(GroupingItemOrder {
                direction: OrderingDirection::Unspecified,
                span: null_order.span,
                null_order: Some(null_order),
            }));
        };
        let start = self.bump();
        let null_order = self.parse_at_reserved(kw!("nulls"), Self::parse_null_order)?;
        Ok(Some(GroupingItemOrder {
            direction,
            span: start.to_end_of(&null_order),
            null_order,
        }))
    }

    fn at_grouping_item_start(&self) -> bool {
        self.at_expression_start(0)
            || self.at_reserved(kw!("rollup"))
            || self.at_reserved(kw!("cube"))
    }
}
