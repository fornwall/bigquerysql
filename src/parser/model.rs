use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_model_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;

        let input_output =
            self.parse_at_unreserved(kw!("input"), Self::parse_input_output_clause)?;
        let transform = self.parse_at_unreserved(kw!("transform"), Self::parse_transform_clause)?;
        let (is_remote, with_connection) = self.parse_remote_with_connection()?;
        let options = self.parse_optional_options_list()?;

        let (query, queries) = if self.eat_reserved(kw!("as")) {
            if self.at_aliased_query_list() {
                (None, Some(self.parse_aliased_query_list()?))
            } else {
                (Some(self.parse_query_after_as()?), None)
            }
        } else {
            (None, None)
        };

        let span = start.to(self.prev_span());
        Ok(CreateModelStatement {
            name,
            input_output,
            transform,
            with_connection,
            options,
            query,
            queries,
            scope,
            is_or_replace,
            is_if_not_exists,
            is_remote,
            span,
        }
        .into())
    }

    fn parse_input_output_clause(&mut self) -> Result<InputOutputClause> {
        let start = self.expect_unreserved(kw!("input"))?;
        let input = self.parse_table_element_list()?;
        self.expect_unreserved(kw!("output"))?;
        let output = self.parse_table_element_list()?;
        for list in [&input, &output] {
            if list.has_constraints() {
                return Err(self.error_unprefixed(
                    list.span,
                    "Syntax error: Element list contains unexpected constraint",
                ));
            }
        }
        Ok(InputOutputClause {
            span: start.to(output.span),
            input,
            output,
        })
    }

    fn parse_transform_clause(&mut self) -> Result<TransformClause> {
        let start = self.expect_unreserved(kw!("transform"))?;
        self.expect_token(&TokenKind::LParen)?;
        let (select_list, select_list_span) = self.parse_select_list()?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(TransformClause {
            select_list,
            select_list_span,
            span: start.to(rparen),
        })
    }

    fn at_aliased_query_list(&self) -> bool {
        self.at_lparen()
            && self.peek_identifier(1)
            && !(self.peek_unreserved(1, kw!("table")) && !self.peek_reserved(2, kw!("as")))
    }

    fn parse_aliased_query_list(&mut self) -> Result<AliasedQueryList> {
        let (queries, _) = self.comma_list_in_parens(Self::parse_aliased_query)?;
        Ok(AliasedQueryList {
            span: list_span(&queries, |q| q.span),
            queries,
        })
    }
}
