use super::Parser;
use super::expr::ExprContext;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectionList {
    /// Of `SELECT`, where `*` is an item.
    Select,
    /// Of `|> EXTEND` or `|> WINDOW`.
    Pipe,
    /// Of `|> AGGREGATE`, whose items take an order.
    PipeWithOrder,
}

pub(super) fn aliased_select_column(expr: Expr, as_span: Span, name: Identifier) -> SelectColumn {
    SelectColumn::Expr {
        span: expr.span_with_parentheses().to(name.span),
        alias: Some(Alias::after_as(as_span, name)),
        expr,
        order: None,
    }
}

impl Parser<'_> {
    pub(super) fn parse_where_clause(&mut self) -> WhereClause {
        let (expr, span) = self.parse_condition_after(kw::WHERE);
        WhereClause { expr, span }
    }

    pub(super) fn parse_having_clause(&mut self) -> Having {
        let (expr, span) = self.parse_condition_after(kw::HAVING);
        Having { expr, span }
    }

    fn parse_condition_after(&mut self, keyword: Keyword) -> (Expr, Span) {
        let start = self.expect(keyword);
        let expr = self.parse_expr(0);
        let span = start.to(expr.span_with_parentheses());
        (expr, span)
    }

    pub(super) fn parse_select(&mut self) -> Box<Select> {
        let mut select = self.parse_select_clause();
        select.from = self.at(kw::FROM).then(|| self.parse_from_clause());
        select.where_clause = self.at(kw::WHERE).then(|| self.parse_where_clause());
        select.group_by = self
            .at(kw::GROUP)
            .then(|| self.parse_group_by_or_all_clause());
        select.having = self.at(kw::HAVING).then(|| self.parse_having_clause());
        select.qualify = self.at(kw::QUALIFY).then(|| {
            let (expr, span) = self.parse_condition_after(kw::QUALIFY);
            Qualify { expr, span }
        });
        select.window_clause = self.at(kw::WINDOW).then(|| self.parse_window_clause(false));
        select.span = select.span.to(self.prev_span());
        select
    }

    pub(super) fn parse_select_clause(&mut self) -> Box<Select> {
        let start = self.span();
        if !self.eat(kw::SELECT) {
            self.fail_unexpected();
        }
        let mut select = Box::new(Select::over_list(
            SelectList {
                items: Vec::new(),
                span: start,
            },
            start,
        ));
        select.hint = self.parse_optional_hint();
        select.with_modifier = self
            .at_with_outside_expression()
            .then(|| self.parse_with_modifier());
        select.distinct = self.eat_choice(&[(kw::DISTINCT, true), (kw::ALL, false)]) == Some(true);
        select.select_as = self.at(kw::AS).then(|| self.parse_select_as());
        if self.at(kw::FROM) {
            self.fail(self.span(), "SELECT list must not be empty");
        }
        select.select_list = self.parse_select_list();
        select.span = start.to(self.prev_span());
        select
    }

    pub(super) fn parse_with_modifier(&mut self) -> WithModifier {
        let start = self.expect(kw::WITH);
        let kind = self.parse_identifier();
        let has_options = self.at_pair(kw::OPTIONS, TokenKind::LParen);
        let options = has_options.then(|| self.parse_optional_options_list());
        WithModifier {
            kind,
            options: options.flatten(),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_select_as(&mut self) -> SelectAs {
        let start = self.expect(kw::AS);
        let is_quoted = matches!(self.kind(), TokenKind::Identifier { quoted: true, .. });
        let mode = if self.eat(kw::STRUCT) {
            SelectAsMode::Struct
        } else {
            let path = self.parse_path_expression();
            match path.names.as_slice() {
                [name] if !is_quoted && name.name.eq_ignore_case("value") => SelectAsMode::Value,
                _ => SelectAsMode::TypeName(path),
            }
        };
        SelectAs {
            mode,
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_select_list(&mut self) -> SelectList {
        self.parse_selection_list(SelectionList::Select)
    }

    pub(super) fn parse_selection_list(&mut self, kind: SelectionList) -> SelectList {
        let (items, trailing_comma) = self.comma_separated_with_trailing_comma(
            |p| p.parse_select_column(kind),
            |p| p.at_select_column_start(kind),
        );
        let span = list_span(&items).to_opt(trailing_comma);
        (items, span).into()
    }

    pub(super) fn at_select_column_start(&self, kind: SelectionList) -> bool {
        (kind == SelectionList::Select && self.at(TokenKind::Star)) || self.at_expression_start()
    }

    fn parse_select_column(&mut self, kind: SelectionList) -> SelectColumn {
        let start = self.span();
        if kind == SelectionList::Select && self.eat(TokenKind::Star) {
            let modifiers = self.at_star_modifier().then(|| self.parse_star_modifiers());
            let span = start.to(self.prev_span());
            return match modifiers {
                Some(modifiers) => {
                    SelectColumn::StarWithModifiers(StarWithModifiers { modifiers, span })
                }
                None => SelectColumn::Star(Star { span }),
            };
        }
        let expr = self.parse_expr_in(ExprContext::DotStarAllowed, 0);
        if self.eat_pair(TokenKind::Dot, TokenKind::Star).is_some() {
            let modifiers = self.at_star_modifier().then(|| self.parse_star_modifiers());
            let span = expr.span_with_parentheses().to(self.prev_span());
            return match modifiers {
                Some(modifiers) => SelectColumn::DotStarWithModifiers(DotStarWithModifiers {
                    expr,
                    modifiers,
                    span,
                }),
                None => SelectColumn::DotStar(DotStar { expr, span }),
            };
        }
        if matches!(self.kind(), TokenKind::AttachedAlias(_)) {
            self.fail(self.span(), "Missing whitespace between literal and alias");
        }
        let alias = self.parse_optional_alias();
        let order = match kind {
            SelectionList::PipeWithOrder => self.parse_grouping_item_order(false),
            SelectionList::Select | SelectionList::Pipe => None,
        };
        SelectColumn::Expr {
            span: expr
                .span_with_parentheses()
                .to_end_of(&alias)
                .to_end_of(&order),
            expr,
            alias,
            order,
        }
    }

    fn at_star_modifier(&self) -> bool {
        self.at_pair(kw::EXCEPT, TokenKind::LParen) || self.at(kw::REPLACE)
    }

    fn parse_star_modifiers(&mut self) -> StarModifiers {
        let start = self.span();
        StarModifiers {
            except: self.at(kw::EXCEPT).then(|| {
                let start = self.bump();
                StarExceptList {
                    columns: self
                        .parenthesized(|p| p.comma_separated(Self::parse_identifier_or_unpack))
                        .into(),
                    span: start.to(self.prev_span()),
                }
            }),
            replace_items: self
                .eat(kw::REPLACE)
                .then(|| self.comma_list_in_parens(Self::parse_star_replace_item))
                .map_or_default(|(items, _)| items),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_star_replace_item(&mut self) -> StarReplaceItem {
        let start = self.span();
        StarReplaceItem {
            expr: self.parse_expr(0),
            name: {
                self.expect(kw::AS);
                self.parse_identifier()
            },
            span: start.to(self.prev_span()),
        }
    }
}
