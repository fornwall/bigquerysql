mod dml;
mod element;
mod insert;
mod label;
mod linear;
mod op;
mod path;
mod subquery;

use super::Parser;
use crate::ast::{GqlOperator, GraphTableBody, GraphTableQuery, Query, TableExpr};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_gql_query(&mut self) -> Result<Query> {
        let start = self.bump();
        let graph = self.parse_path_expression()?;
        self.require_graph_operation_block()?;
        let block = self.parse_graph_operation_block(Vec::new())?;
        let span = start.to(block.span);
        Ok(subquery::graph_subquery_query(Some(graph), block, span))
    }

    #[inline(never)]
    pub(super) fn parse_graph_table_query(&mut self) -> Result<TableExpr> {
        let start = self.bump();
        self.expect(TokenKind::LParen)?;
        let graph = self.parse_path_expression()?;
        self.require_graph_operation_block()?;
        let body = if self.at(kw::MATCH) {
            let match_op = self.parse_graph_match_operator()?;
            if self.at(kw::COLUMNS) {
                let shape = self.parse_graph_shape_clause()?;
                GraphTableBody::Match {
                    match_op: Box::new(match_op),
                    shape: Some(Box::new(shape)),
                }
            } else if self.at(TokenKind::RParen) {
                GraphTableBody::Match {
                    match_op: Box::new(match_op),
                    shape: None,
                }
            } else {
                GraphTableBody::Block(
                    self.parse_graph_operation_block(vec![GqlOperator::Match(Box::new(match_op))])?,
                )
            }
        } else {
            GraphTableBody::Block(self.parse_graph_operation_block(Vec::new())?)
        };
        let rparen = match &body {
            GraphTableBody::Block(_) if !self.at(TokenKind::RParen) => {
                return Err(self.expected_one_of(&[")", "NEXT"]));
            }
            _ => self.expect(TokenKind::RParen)?,
        };
        let alias = self.parse_optional_alias()?;
        let span = start.to(rparen).to_end_of(&alias);
        Ok(TableExpr::GraphTable(Box::new(GraphTableQuery {
            graph: Some(graph),
            body,
            alias,
            postfix: Vec::new(),
            span,
        })))
    }
}
