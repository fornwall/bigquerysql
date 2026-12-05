use super::Parser;
use super::expr::ExprEntry;
use super::group_by::GroupByAllSupport;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::alias::alias_after_as;
use crate::parser::list::list_span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectionList {
    Select,
    Pipe,
    PipeWithOrder,
}

impl SelectionList {
    fn takes_star(self) -> bool {
        matches!(self, SelectionList::Select)
    }

    fn takes_order(self) -> bool {
        matches!(self, SelectionList::PipeWithOrder)
    }
}

pub(super) fn aliased_select_column(expr: Expr, as_span: Span, name: Identifier) -> SelectColumn {
    SelectColumn::Expr {
        span: expr.span().to(name.span),
        alias: Some(alias_after_as(as_span, name)),
        expr,
        order: None,
    }
}

impl Parser<'_> {
    fn parse_keyword_expr_clause<T>(
        &mut self,
        word: KeywordId,
        build: fn(Expr, Span) -> T,
    ) -> Result<T> {
        let start = self.expect_reserved(word)?;
        let expr = self.parse_expr(0)?;
        let span = start.to(expr.span());
        Ok(build(expr, span))
    }

    pub(super) fn parse_where_clause(&mut self) -> Result<WhereClause> {
        self.parse_keyword_expr_clause(kw!("where"), |expr, span| WhereClause { expr, span })
    }

    pub(super) fn parse_select(&mut self) -> Result<Box<Select>> {
        let mut select = self.parse_select_clause()?;
        select.from = self.parse_at_reserved(kw!("from"), Self::parse_from_clause)?;
        self.parse_select_tail(&mut select)?;
        Ok(select)
    }

    fn parse_select_tail(&mut self, select: &mut Select) -> Result<()> {
        select.where_clause = self.parse_at_reserved(kw!("where"), Self::parse_where_clause)?;
        select.group_by = self.parse_at_reserved(kw!("group"), |p| {
            p.parse_group_by_clause(GroupByAllSupport::Allowed)
        })?;
        select.having = self.parse_at_reserved(kw!("having"), Self::parse_having_clause)?;
        select.qualify = self.parse_at_reserved(kw!("qualify"), Self::parse_qualify_clause)?;
        select.window_clause =
            self.parse_at_reserved(kw!("window"), |p| p.parse_window_clause_of(false))?;

        select.span = select.span.to(self.prev_span());
        Ok(())
    }

    pub(super) fn parse_select_clause(&mut self) -> Result<Box<Select>> {
        let start = self.span();
        if !self.eat_reserved(kw!("select")) {
            return Err(self.unexpected());
        }

        let mut select = empty_select(start);
        select.hint = self.parse_optional_hint()?;

        select.with_modifier =
            self.parse_if(self.at_with_outside_expression(), Self::parse_with_modifier)?;

        select.distinct = if self.eat_reserved(kw!("distinct")) {
            true
        } else {
            self.eat_reserved(kw!("all"));
            false
        };

        select.select_as = self.parse_at_reserved(kw!("as"), Self::parse_select_as)?;

        if self.at_reserved(kw!("from")) {
            return Err(self.error(self.span(), "SELECT list must not be empty"));
        }
        (select.select_list, select.select_list_span) = self.parse_select_list()?;
        select.span = start.to(self.prev_span());
        Ok(select)
    }

    pub(super) fn parse_with_modifier(&mut self) -> Result<WithModifier> {
        let start = self.expect_reserved(kw!("with"))?;
        let kind = self.parse_identifier()?;
        let options =
            if self.at_unreserved(kw!("options")) && self.peek_token(1, &TokenKind::LParen) {
                self.bump();
                Some(self.parse_options_list()?)
            } else {
                None
            };
        let span = start.to(kind.span).to_end_of(&options);
        Ok(WithModifier {
            kind,
            options,
            span,
        })
    }

    fn parse_select_as(&mut self) -> Result<SelectAs> {
        let start = self.expect_reserved(kw!("as"))?;

        if let Some(end) = self.eat_reserved_span(kw!("struct")) {
            return Ok(SelectAs {
                mode: SelectAsMode::Struct,
                span: start.to(end),
            });
        }

        let first_unquoted = matches!(self.kind(), TokenKind::Identifier { quoted: false, .. });
        let path = self.parse_path_expression()?;
        let is_value = first_unquoted
            && path.names.len() == 1
            && path.names[0].name.eq_ignore_ascii_case("value");
        let span = start.to(path.span);
        let mode = if is_value {
            SelectAsMode::Value
        } else {
            SelectAsMode::TypeName(path)
        };
        Ok(SelectAs { mode, span })
    }

    pub(super) fn parse_having_clause(&mut self) -> Result<Having> {
        self.parse_keyword_expr_clause(kw!("having"), |expr, span| Having { expr, span })
    }

    fn parse_qualify_clause(&mut self) -> Result<Qualify> {
        self.parse_keyword_expr_clause(kw!("qualify"), |expr, span| Qualify { expr, span })
    }

    pub(super) fn parse_select_list(&mut self) -> Result<(Vec<SelectColumn>, Span)> {
        self.parse_selection_list(SelectionList::Select)
    }

    pub(super) fn parse_selection_list(
        &mut self,
        kind: SelectionList,
    ) -> Result<(Vec<SelectColumn>, Span)> {
        let (columns, trailing_comma) = self.comma_separated_with_trailing_comma(
            |p| p.parse_select_column(kind),
            |p| p.at_select_column_start(kind),
        )?;
        let span = list_span(&columns, SelectColumn::span).to_opt(trailing_comma);
        Ok((columns, span))
    }

    pub(super) fn at_select_column_start(&self, kind: SelectionList) -> bool {
        (kind.takes_star() && self.at_token(&TokenKind::Star)) || self.at_expression_start(0)
    }

    fn parse_select_column(&mut self, kind: SelectionList) -> Result<SelectColumn> {
        if kind.takes_star() && self.at_token(&TokenKind::Star) {
            let star_span = self.bump();
            if self.at_star_modifier() {
                let modifiers = self.parse_star_modifiers()?;
                let span = star_span.to(modifiers.span);
                return Ok(SelectColumn::StarWithModifiers { modifiers, span });
            }
            return Ok(SelectColumn::Star { span: star_span });
        }
        let expr = self.parse_expr_entering(ExprEntry::DotStarAllowed, 0)?;
        self.parse_select_column_tail(kind, expr)
    }

    fn parse_select_column_tail(
        &mut self,
        kind: SelectionList,
        expr: Expr,
    ) -> Result<SelectColumn> {
        if self.at_dot_star() {
            self.bump();
            let star = self.bump();
            let star_end = expr.span().to(star);
            if self.at_star_modifier() {
                let modifiers = self.parse_star_modifiers()?;
                return Ok(SelectColumn::DotStarWithModifiers {
                    span: star_end.to(modifiers.span),
                    expr,
                    modifiers,
                });
            }
            return Ok(SelectColumn::DotStar {
                expr,
                span: star_end,
            });
        }
        if matches!(self.kind(), TokenKind::AttachedAlias) {
            return Err(self.error(self.span(), "Missing whitespace between literal and alias"));
        }
        let alias = self.parse_optional_alias()?;
        let mut span = expr.span().to_end_of(&alias);
        let order = if kind.takes_order() {
            let order = self.parse_grouping_item_order(false)?;
            span = span.to_end_of(&order);
            order
        } else {
            None
        };
        Ok(SelectColumn::Expr {
            expr,
            alias,
            order,
            span,
        })
    }

    pub(in crate::parser) fn at_dot_star(&self) -> bool {
        self.at_token(&TokenKind::Dot) && self.peek_token(1, &TokenKind::Star)
    }

    fn at_star_modifier(&self) -> bool {
        (self.at_reserved(kw!("except")) && self.peek_token(1, &TokenKind::LParen))
            || self.at_unreserved(kw!("replace"))
    }

    fn parse_star_modifiers(&mut self) -> Result<StarModifiers> {
        let start = self.span();
        let except = self.parse_at_reserved(kw!("except"), Self::parse_star_except_list)?;

        let replace_items = if self.eat_unreserved(kw!("replace")) {
            self.comma_list_in_parens(Self::parse_star_replace_item)?.0
        } else {
            Vec::new()
        };

        let end = self.prev_span();
        Ok(StarModifiers {
            except,
            replace_items,
            span: start.to(end),
        })
    }

    fn parse_star_except_list(&mut self) -> Result<StarExceptList> {
        let start = self.expect_reserved(kw!("except"))?;
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let columns = self.comma_separated(Self::parse_identifier_or_unpack)?;
        let close = self.expect_token(&TokenKind::RParen)?;
        Ok(StarExceptList {
            columns,
            list_span: lparen.to(close),
            span: start.to(close),
        })
    }

    fn parse_star_replace_item(&mut self) -> Result<StarReplaceItem> {
        let expr = self.parse_expr(0)?;
        self.expect_reserved(kw!("as"))?;
        let name = self.parse_identifier()?;
        Ok(StarReplaceItem {
            span: expr.span().to(name.span),
            expr,
            name,
        })
    }
}

fn empty_select(span: Span) -> Box<Select> {
    Box::new(Select::over_list(Vec::new(), span, span))
}
