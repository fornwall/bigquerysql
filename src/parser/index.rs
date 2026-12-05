use super::Parser;
use super::dml::WithOffsetSite;
use super::list::{ListCloser, list_span};
use super::query::OrderingItemKind;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn at_create_index_head(&self) -> bool {
        [
            kw!("unique"),
            kw!("null_filtered"),
            kw!("search"),
            kw!("vector"),
            kw!("ai"),
            kw!("index"),
        ]
        .iter()
        .any(|&word| self.at_unreserved(word))
    }

    pub(super) fn parse_create_index_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_unique = self.eat_unreserved(kw!("unique"));
        let null_filtered = self.eat_unreserved_span(kw!("null_filtered"));

        let index_type = if self.eat_unreserved(kw!("search")) {
            IndexType::Search
        } else if self.eat_unreserved(kw!("vector")) {
            IndexType::Vector
        } else if self.eat_unreserved(kw!("ai")) {
            IndexType::Ai
        } else {
            IndexType::Default
        };
        self.expect_unreserved(kw!("index"))?;

        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        if !self.eat_reserved(kw!("on")) {
            return Err(self.expected_dot_or(Expectation::Keyword("on")));
        }
        let target = self.parse_path_expression()?;
        let table_alias = self.parse_optional_alias()?;
        let unnest = self.parse_index_unnest_expression_list()?;
        let items = self.parse_index_order_by_and_options()?;
        let storing = self.parse_index_storing_list()?;

        let partition_by = self.parse_optional_partition_by_no_hint()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        if self.at_comma() && partition_by.is_none() && with_connection.is_none() {
            let comma = self.bump();
            self.expect_unreserved(kw!("interleave"))?;
            self.expect_reserved(kw!("in"))?;
            self.parse_path_expression()?;
            return Err(self.error(comma, "Expected end of input but got \",\""));
        }

        if let Some(null_filtered) = null_filtered {
            return Err(self.error_unprefixed(
                null_filtered,
                "null_filtered is not a supported object type",
            ));
        }

        let span = start.to(self.prev_span());
        Ok(CreateIndexStatement {
            name,
            target,
            table_alias,
            unnest,
            items,
            storing,
            partition_by,
            with_connection,
            options,
            is_unique,
            index_type,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    fn parse_index_unnest_expression_list(&mut self) -> Result<Option<IndexUnnestExpressionList>> {
        if !self.at_reserved(kw!("unnest")) {
            return Ok(None);
        }
        let mut items = Vec::new();
        while self.at_reserved(kw!("unnest")) {
            let unnest = self.parse_unnest_expression()?;
            let alias = self.parse_optional_alias()?;
            let with_offset = self.parse_with_offset_of(WithOffsetSite::IndexUnnest)?;
            items.push(UnnestExpressionWithOptAliasAndOffset {
                span: unnest.span.to_end_of(&alias).to_end_of(&with_offset),
                unnest,
                alias,
                with_offset,
            });
        }
        let span = list_span(&items, |i| i.span);
        Ok(Some(IndexUnnestExpressionList { items, span }))
    }

    fn parse_index_order_by_and_options(&mut self) -> Result<IndexItemList> {
        let lparen = self.expect_token(&TokenKind::LParen)?;

        if self.eat_reserved(kw!("all")) {
            self.expect_unreserved(kw!("columns"))?;
            let column_options = if self.at_reserved(kw!("with")) {
                Some(Box::new(self.parse_with_column_options()?))
            } else if !self.at_rparen() {
                return Err(
                    self.expected_one_of(&[Expectation::Token(")"), Expectation::Keyword("with")])
                );
            } else {
                None
            };
            let rparen = self.expect_token(&TokenKind::RParen)?;
            return Ok(IndexItemList {
                items: IndexItems::AllColumns(column_options),
                span: lparen.to(rparen),
            });
        }

        if self.at_unreserved(kw!("auto")) && self.peek_unreserved(1, kw!("columns")) {
            self.bump();
            self.bump();
            let rparen = self.expect_token(&TokenKind::RParen)?;
            return Ok(IndexItemList {
                items: IndexItems::AutoColumns,
                span: lparen.to(rparen),
            });
        }

        let (items, rparen) = self.parse_index_item_list_body()?;
        Ok(IndexItemList {
            items: IndexItems::Ordering(items),
            span: lparen.to(rparen),
        })
    }

    fn parse_with_column_options(&mut self) -> Result<IndexItemList> {
        self.bump();
        self.expect_unreserved(kw!("column"))?;
        self.expect_unreserved(kw!("options"))?;
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let (items, _) = self.parse_index_item_list_body()?;
        let span = lparen.to(list_span(&items, |i| i.span));
        Ok(IndexItemList {
            items: IndexItems::Ordering(items),
            span,
        })
    }

    fn parse_index_item_list_body(&mut self) -> Result<(Vec<OrderingExpression>, Span)> {
        let items =
            self.comma_separated(|p| p.parse_ordering_expression(OrderingItemKind::WithOptions))?;
        Ok((items, self.expect_list_close(ListCloser::Paren)?))
    }

    fn parse_index_storing_list(&mut self) -> Result<Option<IndexStoringExpressionList>> {
        if !self.eat_unreserved(kw!("storing")) {
            return Ok(None);
        }
        let (exprs, span) = self.comma_list_in_parens(|p| p.parse_expr(0))?;
        Ok(Some(IndexStoringExpressionList { exprs, span }))
    }
}
