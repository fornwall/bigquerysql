use super::Parser;
use super::create::CreateHead;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_model(&mut self, head: CreateHead) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let input_output = self.parse_at(kw::INPUT, Self::parse_input_output_clause)?;
        let transform = self.parse_at(kw::TRANSFORM, Self::parse_transform_clause)?;
        let is_remote = self.eat(kw::REMOTE);
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;
        let (mut query, mut queries) = (None, None);
        if self.eat(kw::AS) {
            if self.at_aliased_query_list() {
                queries = Some(self.parse_aliased_query_list()?);
            } else {
                query = Some(self.parse_query_after_as()?);
            }
        }
        Ok(CreateModelStatement {
            name,
            input_output,
            transform,
            with_connection,
            options,
            query,
            queries,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            is_remote,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_input_output_clause(&mut self) -> Result<InputOutputClause> {
        let start = self.bump();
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
        let start = self.bump();
        let ((select_list, select_list_span), parens) =
            self.parenthesized(Self::parse_select_list)?;
        Ok(TransformClause {
            select_list,
            select_list_span,
            span: start.to(parens),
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
            span: list_span(&queries),
            queries,
        })
    }
}
