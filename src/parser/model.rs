use super::Parser;
use super::create::CreateHead;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_model(&mut self, head: CreateHead) -> Statement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        let input_output = self.at(kw::INPUT).then(|| self.parse_input_output_clause());
        let transform = self
            .at(kw::TRANSFORM)
            .then(|| self.parse_transform_clause());
        let is_remote = self.eat(kw::REMOTE);
        let with_connection = self.parse_optional_with_connection_clause();
        let options = self.parse_optional_options_list();
        let (mut query, mut queries) = (None, None);
        if self.eat(kw::AS) {
            if self.at_aliased_query_list() {
                queries = Some(self.parse_aliased_query_list());
            } else {
                query = Some(self.parse_query_after_as());
            }
        }
        CreateModelStatement {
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
        .into()
    }

    fn parse_input_output_clause(&mut self) -> InputOutputClause {
        let start = self.bump();
        let input = self.parse_table_element_list();
        self.expect(kw::OUTPUT);
        let output = self.parse_table_element_list();
        for list in [&input, &output] {
            if list.has_constraints() {
                self.fail_unprefixed(
                    list.span,
                    "Syntax error: Element list contains unexpected constraint",
                );
            }
        }
        InputOutputClause {
            span: start.to(output.span),
            input,
            output,
        }
    }

    fn parse_transform_clause(&mut self) -> TransformClause {
        let start = self.bump();
        let (select_list, parens) = self.parenthesized(Self::parse_select_list);
        let span = start.to(parens);
        TransformClause {
            list: TransformList(Select::over_list(select_list, span)),
            span,
        }
    }

    fn at_aliased_query_list(&self) -> bool {
        self.at(TokenKind::LParen)
            && self.identifier_at(1)
            && !(self.at_nth(1, kw::TABLE) && !self.at_nth(2, kw::AS))
    }

    fn parse_aliased_query_list(&mut self) -> AliasedQueryList {
        let (queries, _) = self.comma_list_in_parens(Self::parse_aliased_query);
        queries.into()
    }
}
