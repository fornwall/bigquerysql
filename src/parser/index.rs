use super::Parser;
use super::create::CreateHead;
use super::query::OrderingItemKind;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_index(&mut self, head: CreateHead) -> Result<Statement> {
        let is_unique = self.eat(kw::UNIQUE);
        let null_filtered = self.eat_span(kw::NULL_FILTERED);
        let index_type = self.eat_choice(&[
            (kw::SEARCH, IndexType::Search),
            (kw::VECTOR, IndexType::Vector),
            (kw::AI, IndexType::Ai),
        ]);
        self.expect(kw::INDEX)?;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.expect_after_path(kw::ON)?;
        let target = self.parse_path_expression()?;
        let table_alias = self.parse_optional_alias()?;
        let unnest = self.parse_index_unnest_expression_list()?;
        let items = self.parse_index_order_by_and_options()?;
        let storing = self.parse_index_storing_list()?;

        let partition_by = self.parse_optional_partition_by_without_hint()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        if self.at(TokenKind::Comma) && partition_by.is_none() && with_connection.is_none() {
            let comma = self.bump();
            self.expect_all(&[kw::INTERLEAVE, kw::IN])?;
            self.parse_path_expression()?;
            return Err(self.error(comma, "Expected end of input but got \",\""));
        }

        if let Some(null_filtered) = null_filtered {
            return Err(self.error_unprefixed(
                null_filtered,
                "null_filtered is not a supported object type",
            ));
        }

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
            index_type: index_type.unwrap_or(IndexType::Default),
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_index_unnest_expression_list(&mut self) -> Result<Option<IndexUnnestExpressionList>> {
        if !self.at(kw::UNNEST) {
            return Ok(None);
        }
        let mut items = Vec::new();
        while self.at(kw::UNNEST) {
            let unnest = self.parse_unnest_expression()?;
            let alias = self.parse_optional_alias()?;
            let with_offset = self.parse_with_offset(Self::parse_optional_alias)?;
            items.push(UnnestExpressionWithOptAliasAndOffset {
                span: unnest.span.to_end_of(&alias).to_end_of(&with_offset),
                unnest,
                alias,
                with_offset,
            });
        }
        Ok(Some(items.into()))
    }

    fn parse_index_order_by_and_options(&mut self) -> Result<IndexItemList> {
        let lparen = self.expect(TokenKind::LParen)?;
        if self.eat(kw::ALL) {
            self.expect(kw::COLUMNS)?;
            if !self.at(kw::WITH) && !self.at(TokenKind::RParen) {
                return Err(self.expected_one_of(&[")", "WITH"]));
            }
            let column_options = self.parse_after(kw::WITH, |p| {
                p.expect_all(&[kw::COLUMN, kw::OPTIONS])?;
                let lparen = p.expect(TokenKind::LParen)?;
                let items = p.comma_separated(Self::parse_index_item)?;
                let span = lparen.to(list_span(&items));
                p.expect_list_close(TokenKind::RParen)?;
                Ok(Box::new(IndexItemList { items, span }))
            })?;
            let span = lparen.to(self.expect(TokenKind::RParen)?);
            let columns = IndexAllColumns {
                column_options,
                span,
            };
            return Ok(vec![IndexItem::AllColumns { columns, span }].into());
        }
        if self.eat_pair(kw::AUTO, kw::COLUMNS).is_some() {
            let span = lparen.to(self.expect(TokenKind::RParen)?);
            let columns = IndexAutoColumns { span };
            return Ok(vec![IndexItem::AutoColumns { columns, span }].into());
        }
        let items = self.comma_separated(Self::parse_index_item)?;
        let span = lparen.to(self.expect_list_close(TokenKind::RParen)?);
        Ok(IndexItemList { items, span })
    }

    fn parse_index_item(&mut self) -> Result<IndexItem> {
        self.parse_ordering_expression(OrderingItemKind::WithOptions)
            .map(|item| IndexItem::Ordering(Box::new(item)))
    }

    fn parse_index_storing_list(&mut self) -> Result<Option<IndexStoringExpressionList>> {
        self.parse_after(kw::STORING, |p| {
            let (exprs, span) = p.comma_list_in_parens(|p| p.parse_expr(0))?;
            Ok(IndexStoringExpressionList { items: exprs, span })
        })
    }
}
