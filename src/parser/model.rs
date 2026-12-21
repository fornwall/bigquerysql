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

        let input_output = self.parse_at_keyword(kw::INPUT, Self::parse_input_output_clause)?;
        let transform = self.parse_at_keyword(kw::TRANSFORM, Self::parse_transform_clause)?;
        let (is_remote, with_connection) = self.parse_remote_with_connection()?;
        let options = self.parse_optional_options_list()?;

        let (query, queries) = if self.eat(kw::AS) {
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
        let start = self.expect(kw::INPUT)?;
        let input = self.parse_table_element_list()?;
        self.expect(kw::OUTPUT)?;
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
        let start = self.expect(kw::TRANSFORM)?;
        self.expect(TokenKind::LParen)?;
        let (select_list, select_list_span) = self.parse_select_list()?;
        let rparen = self.expect(TokenKind::RParen)?;
        Ok(TransformClause {
            select_list,
            select_list_span,
            span: start.to(rparen),
        })
    }

    fn at_aliased_query_list(&self) -> bool {
        self.at(TokenKind::LParen)
            && self.identifier_at(1)
            && !(self.at_nth(1, kw::TABLE) && !self.at_nth(2, kw::AS))
    }

    fn parse_aliased_query_list(&mut self) -> Result<AliasedQueryList> {
        let (queries, _) = self.comma_list_in_parens(Self::parse_aliased_query)?;
        Ok(AliasedQueryList {
            span: list_span(&queries, |q| q.span),
            queries,
        })
    }
}
