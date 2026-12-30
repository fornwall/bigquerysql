use super::Parser;
use super::create::CreateHead;
use super::query::OrderingItemKind;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_index(&mut self, head: CreateHead) -> Statement {
        let is_unique = self.eat(kw::UNIQUE);
        let null_filtered = self.eat_span(kw::NULL_FILTERED);
        let index_type = self.eat_choice(&[
            (kw::SEARCH, IndexType::Search),
            (kw::VECTOR, IndexType::Vector),
            (kw::AI, IndexType::Ai),
        ]);
        if index_type.is_some() {
            self.expect(kw::INDEX);
        } else if null_filtered.is_some() {
            self.expect_or(kw::INDEX, &["AI", "SEARCH", "VECTOR"]);
        } else if !self.eat(kw::INDEX) {
            self.fail_unexpected();
        }
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        self.expect_or(kw::ON, &["."]);
        let target = self.parse_path_expression();
        let table_alias = self.parse_optional_alias();
        let unnest = self.parse_index_unnest_expression_list();
        let items = self.parse_index_order_by_and_options();
        let storing = self.parse_index_storing_list();

        let partition_by = self.parse_optional_partition_by(false);
        let with_connection = self.parse_optional_with_connection_clause();
        let options = self.parse_optional_options_list();

        if self.at(TokenKind::Comma) && partition_by.is_none() && with_connection.is_none() {
            let comma = self.bump();
            self.expect_all(&[kw::INTERLEAVE, kw::IN]);
            self.parse_path_expression();
            self.fail(comma, "Expected end of input but got \",\"");
        }

        if let Some(null_filtered) = null_filtered {
            self.fail_unprefixed(
                null_filtered,
                "null_filtered is not a supported object type",
            );
        }

        CreateIndexStatement {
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
        .into()
    }

    fn parse_index_unnest_expression_list(&mut self) -> Option<IndexUnnestExpressionList> {
        if !self.at(kw::UNNEST) {
            return None;
        }
        let mut items = Vec::new();
        while self.at(kw::UNNEST) {
            let unnest = self.parse_unnest_expression();
            let alias = self.parse_optional_alias();
            let with_offset = self.parse_with_offset(Self::parse_optional_alias);
            items.push(UnnestExpressionWithOptAliasAndOffset {
                span: unnest.span.to_end_of(&alias).to_end_of(&with_offset),
                unnest,
                alias,
                with_offset,
            });
        }
        Some(items.into())
    }

    fn parse_index_order_by_and_options(&mut self) -> IndexItemList {
        let lparen = self.expect(TokenKind::LParen);
        if self.eat_all(&[kw::ALL, kw::COLUMNS]) {
            if !self.at(kw::WITH) && !self.at(TokenKind::RParen) {
                self.fail_expected(&[")", "WITH"]);
            }
            let column_options = self.eat(kw::WITH).then(|| {
                self.expect_all(&[kw::COLUMN, kw::OPTIONS]);
                let lparen = self.expect(TokenKind::LParen);
                let items = self.comma_separated(Self::parse_index_item);
                let span = lparen.to(list_span(&items));
                self.expect_or(TokenKind::RParen, &[","]);
                Box::new((items, span).into())
            });
            let span = lparen.to(self.expect(TokenKind::RParen));
            let columns = IndexAllColumns {
                column_options,
                span,
            };
            return vec![IndexItem::AllColumns { columns, span }].into();
        }
        if self.eat_pair(kw::AUTO, kw::COLUMNS).is_some() {
            let span = lparen.to(self.expect(TokenKind::RParen));
            let columns = IndexAutoColumns { span };
            return vec![IndexItem::AutoColumns { columns, span }].into();
        }
        let items = self.comma_separated(Self::parse_index_item);
        let span = lparen.to(self.expect_or(TokenKind::RParen, &[","]));
        (items, span).into()
    }

    fn parse_index_item(&mut self) -> IndexItem {
        let item = self.parse_ordering_expression(OrderingItemKind::WithOptions);
        IndexItem::Ordering(Box::new(item))
    }

    fn parse_index_storing_list(&mut self) -> Option<IndexStoringExpressionList> {
        self.eat(kw::STORING)
            .then(|| self.comma_list_in_parens(|p| p.parse_expr(0)).into())
    }
}
