mod dml;
mod element;
mod label;
mod linear;
mod op;
mod path;
mod subquery;

use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_gql_query(&mut self) -> Query {
        let start = self.bump();
        let graph = self.parse_path_expression();
        self.require_graph_operation_block();
        let block = self.parse_graph_operation_block(Vec::new());
        let span = start.to(block.span);
        Query::bare(subquery::graph_query_body(Some(graph), block, span), span)
    }

    #[inline(never)]
    pub(super) fn parse_graph_table_query(&mut self) -> TableExpr {
        let start = self.bump();
        self.expect(TokenKind::LParen);
        let graph = self.parse_path_expression();
        self.require_graph_operation_block();
        let mut operators = Vec::new();
        let mut body = None;
        if self.at(kw::MATCH) {
            let match_op = Box::new(self.parse_graph_match_operator());
            if self.at(kw::COLUMNS) || self.at(TokenKind::RParen) {
                let columns = self
                    .at(kw::COLUMNS)
                    .then(|| self.parse_graph_table_columns());
                body = Some(GraphTableBody::Match {
                    match_op,
                    columns: columns.map(Box::new),
                });
            } else {
                operators.push(GqlOperator::Match(match_op));
            }
        }
        let body = match body {
            Some(body) => body,
            None => {
                let block = self.parse_graph_operation_block(operators);
                if !self.at(TokenKind::RParen) {
                    self.fail_expected_one_of(&[")", "NEXT"]);
                }
                GraphTableBody::Block(block)
            }
        };
        self.expect(TokenKind::RParen);
        TableExpr::GraphTable(Box::new(GraphTableQuery {
            graph: Some(graph),
            body,
            alias: self.parse_optional_alias(),
            postfix: Vec::new(),
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_graph_table_columns(&mut self) -> Select {
        let start = self.bump();
        let (select_list, parens) = self.parenthesized(Self::parse_select_list);
        Select::over_list(select_list, start.to(parens))
    }
}
