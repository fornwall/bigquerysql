use crate::ast::{
    Expr, GqlFilter, GqlFor, GqlInlineSubqueryCall, GqlLet, GqlLetVariableDefinition, GqlMatch,
    GqlNamedCall, GqlOperator, GqlOrderByAndPage, GqlPage, GqlPageLimit, GqlPageOffset, GqlReturn,
    GqlWith, GqlYieldItem, GqlYieldItemList, Hint, IdentifierList, Query, Select, SelectColumn,
    WhereClause,
};
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::dml::WithOffsetSite;
use crate::parser::group_by::GroupByAllSupport;
use crate::parser::list::list_span;
use crate::parser::query::OrderingItemKind;

fn inline_subquery_call(
    start: Span,
    subquery: Box<Query>,
    names: Option<IdentifierList>,
    partitioning: bool,
    optional: bool,
) -> GqlOperator {
    let span = start.to(subquery.span);
    GqlOperator::InlineSubqueryCall(Box::new(GqlInlineSubqueryCall {
        subquery,
        names,
        partitioning,
        optional,
        span,
    }))
}

impl Parser<'_> {
    pub(super) fn parse_graph_call_operator_core(
        &mut self,
        optional: Option<Span>,
    ) -> Result<GqlOperator> {
        let call = self.bump();
        let start = optional.unwrap_or(call);
        let is_optional = optional.is_some();
        if self.at_lparen() {
            let names = self.parse_parenthesized_identifier_list()?;
            let subquery = self.parse_braced_graph_subquery()?;
            return Ok(inline_subquery_call(
                start,
                subquery,
                Some(names),
                false,
                is_optional,
            ));
        }
        let per =
            self.parse_after_keyword(kw!("per"), Self::parse_parenthesized_identifier_list)?;
        if self.at_token(&TokenKind::LBrace) {
            let subquery = self.parse_braced_graph_subquery()?;
            let partitioning = per.is_some();
            return Ok(inline_subquery_call(
                start,
                subquery,
                per,
                partitioning,
                is_optional,
            ));
        }
        let tvf = self.parse_graph_call_tvf()?;
        let yield_items = self.parse_if(
            self.at_keyword(kw!("yield")),
            Self::parse_graph_yield_clause,
        )?;
        let end = yield_items.as_ref().map_or(tvf.span, |y| y.span);
        Ok(GqlOperator::NamedCall(Box::new(GqlNamedCall {
            tvf,
            yield_items,
            per,
            optional: is_optional,
            span: start.to(end),
        })))
    }

    fn parse_parenthesized_identifier_list(&mut self) -> Result<IdentifierList> {
        let open = self.expect_token(&TokenKind::LParen)?;
        let names = self.comma_separated_until(&TokenKind::RParen, Self::parse_identifier)?;
        let close = self.expect_token(&TokenKind::RParen)?;
        Ok(IdentifierList {
            names,
            span: open.to(close),
        })
    }

    fn parse_graph_yield_clause(&mut self) -> Result<GqlYieldItemList> {
        let start = self.bump();
        let items = self.comma_separated(|p| {
            let name = p.parse_identifier()?;
            let alias = p.parse_optional_alias_with_required_as()?;
            let span = name.span.to_end_of(&alias);
            Ok(GqlYieldItem { name, alias, span })
        })?;
        let end = list_span(&items, |i| i.span);
        Ok(GqlYieldItemList {
            items,
            span: start.to(end),
        })
    }

    pub(super) fn parse_graph_let_operator(&mut self) -> Result<GqlLet> {
        let start = self.bump();
        let defs = self.comma_separated(Self::parse_graph_let_variable_definition)?;
        let defs_span = list_span(&defs, |d| d.span);
        Ok(GqlLet {
            defs,
            defs_span,
            span: start.to(defs_span),
        })
    }

    fn parse_graph_let_variable_definition(&mut self) -> Result<GqlLetVariableDefinition> {
        let name = self.parse_identifier()?;
        self.expect_token(&TokenKind::Eq)?;
        let value = self.parse_expr(0)?;
        Ok(GqlLetVariableDefinition {
            span: name.span.to(value.span()),
            name,
            value,
        })
    }

    pub(super) fn parse_graph_filter_operator(&mut self) -> Result<GqlFilter> {
        let start = self.bump();
        let where_clause = if self.at_keyword(kw!("where")) {
            self.parse_where_clause()?
        } else {
            let expr = self.parse_expr(0)?;
            WhereClause {
                span: start.to(expr.span()),
                expr,
            }
        };
        Ok(GqlFilter {
            span: start.to(where_clause.span),
            where_clause,
        })
    }

    fn parse_graph_page_clause<T>(&mut self, build: fn(Expr, Span) -> T) -> Result<T> {
        let start = self.bump();
        let value = self.parse_possibly_cast_int_literal_or_parameter()?;
        let span = start.to(value.span());
        Ok(build(value, span))
    }

    fn parse_graph_offset_clause(&mut self) -> Result<GqlPageOffset> {
        self.parse_graph_page_clause(|value, span| GqlPageOffset { value, span })
    }

    fn parse_graph_limit_clause(&mut self) -> Result<GqlPageLimit> {
        self.parse_graph_page_clause(|value, span| GqlPageLimit { value, span })
    }

    pub(super) fn parse_graph_with_operator(&mut self) -> Result<Box<GqlWith>> {
        let start = self.bump();
        let mut with = empty_graph_with(start);
        let (distinct, modifier) = self.parse_graph_all_or_distinct();
        let hint = self.parse_optional_hint()?;
        let end = self.parse_graph_select_body(&mut with.select, distinct, modifier, hint)?;
        with.span = start.to(end);
        Ok(with)
    }

    pub(super) fn parse_graph_for_operator(&mut self) -> Result<GqlFor> {
        let start = self.bump();
        let name = self.parse_identifier()?;
        self.expect_keyword(kw!("in"))?;
        let expr = self.parse_expr(0)?;
        let with_offset = self.parse_with_offset_of(WithOffsetSite::GraphFor)?;
        let span = start.to(expr.span()).to_end_of(&with_offset);
        Ok(GqlFor {
            name,
            expr,
            with_offset,
            span,
        })
    }

    fn parse_graph_all_or_distinct(&mut self) -> (bool, Option<Span>) {
        if self.at_keyword(kw!("all")) {
            (false, Some(self.bump()))
        } else if self.at_keyword(kw!("distinct")) {
            (true, Some(self.bump()))
        } else {
            (false, None)
        }
    }

    fn parse_graph_select_body(
        &mut self,
        select: &mut Select,
        distinct: bool,
        modifier: Option<Span>,
        hint: Option<Hint>,
    ) -> Result<Span> {
        let select_list = self.comma_separated(Self::parse_graph_return_item)?;
        let list_span = list_span(&select_list, SelectColumn::span);
        let group_by = self.parse_at_keyword(kw!("group"), |p| {
            p.parse_group_by_clause(GroupByAllSupport::Allowed)
        })?;
        let end = group_by.as_ref().map_or(list_span, |g| g.span);
        let start = list_span.to_end_of(&hint).to_opt(modifier);
        select.select_list = select_list;
        select.select_list_span = list_span;
        select.span = start.to(end);
        select.hint = hint;
        select.distinct = distinct;
        select.group_by = group_by;
        Ok(end)
    }

    pub(super) fn parse_graph_match_operator(&mut self) -> Result<GqlMatch> {
        let start = self.bump();
        let hint = self.parse_optional_hint()?;
        let pattern = self.parse_graph_pattern()?;
        Ok(GqlMatch {
            span: start.to(pattern.span),
            pattern,
            hint: hint.map(Box::new),
            optional: false,
        })
    }

    pub(super) fn parse_graph_return_operator(&mut self) -> Result<Box<GqlReturn>> {
        let start = self.bump();
        let mut ret = empty_graph_return(start);
        let hint = self.parse_optional_hint()?;
        let (distinct, modifier) = self.parse_graph_all_or_distinct();
        let body_end = self.parse_graph_select_body(&mut ret.select, distinct, modifier, hint)?;
        ret.order_by_and_page = self.parse_graph_order_and_page()?;
        let end = ret.order_by_and_page.as_ref().map_or(body_end, |p| p.span);
        ret.span = start.to(end);
        Ok(ret)
    }

    fn parse_graph_order_and_page(&mut self) -> Result<Option<GqlOrderByAndPage>> {
        let empty_here = self.empty_span_after_prev();
        let order_by = self.parse_if(self.at_keyword(kw!("order")), |p| {
            p.parse_order_by_clause_of(false, OrderingItemKind::Graph)
        })?;
        let page = self.parse_graph_page()?;
        let order_by_and_page = (order_by.is_some() || page.is_some()).then(|| {
            let start = order_by.as_ref().map_or(empty_here, |o| o.span);
            let span = start.to(page.as_ref().map_or(start, |p| p.span));
            GqlOrderByAndPage {
                order_by,
                page,
                span,
            }
        });
        Ok(order_by_and_page)
    }

    #[inline(never)]
    pub(super) fn parse_graph_page(&mut self) -> Result<Option<GqlPage>> {
        let offset = self.parse_if(
            self.at_keyword(kw!("offset")) || self.at_keyword(kw!("skip")),
            Self::parse_graph_offset_clause,
        )?;
        let limit = self.parse_if(
            self.at_keyword(kw!("limit")),
            Self::parse_graph_limit_clause,
        )?;
        let span = match (&offset, &limit) {
            (Some(o), Some(l)) => o.span.to(l.span),
            (Some(o), None) => o.span,
            (None, Some(l)) => l.span,
            (None, None) => return Ok(None),
        };
        Ok(Some(GqlPage {
            offset,
            limit,
            span,
        }))
    }

    fn parse_graph_return_item(&mut self) -> Result<SelectColumn> {
        if self.at_token(&TokenKind::Star) {
            return Ok(SelectColumn::Star { span: self.bump() });
        }
        let expr = self.parse_expr(0)?;
        let alias = self.parse_optional_alias_with_required_as()?;
        let span = expr.span().to_end_of(&alias);
        Ok(SelectColumn::Expr {
            expr,
            alias,
            order: None,
            span,
        })
    }

    pub(super) fn parse_graph_shape_clause(&mut self) -> Result<Select> {
        let start = self.bump();
        self.expect_token(&TokenKind::LParen)?;
        let (select_list, select_list_span) = self.parse_select_list()?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(Select::over_list(
            select_list,
            select_list_span,
            start.to(rparen),
        ))
    }
}

fn empty_graph_with(span: Span) -> Box<GqlWith> {
    Box::new(GqlWith {
        select: Select::over_list(Vec::new(), span, span),
        span,
    })
}

fn empty_graph_return(span: Span) -> Box<GqlReturn> {
    Box::new(GqlReturn {
        select: Select::over_list(Vec::new(), span, span),
        order_by_and_page: None,
        span,
    })
}
