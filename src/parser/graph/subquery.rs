use super::linear::gql_operator_list;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

pub(super) fn graph_query_body(
    graph: Option<PathExpression>,
    block: GqlOperatorList,
    span: Span,
) -> QueryBody {
    QueryBody::Gql(Box::new(GqlQuery {
        graph_table: GraphTableQuery {
            graph,
            body: GraphTableBody::Block(block),
            alias: None,
            postfix: Vec::new(),
            span,
        },
        span,
    }))
}

impl Parser<'_> {
    pub(in crate::parser) fn parse_braced_graph_subquery(&mut self) -> Result<Box<Query>> {
        let open = self.expect(TokenKind::LBrace)?;
        let graph = self.parse_optional_graph_name()?;
        self.require_graph_operation_block()?;
        let block = self.recurse(|p| p.parse_graph_operation_block(Vec::new()))?;
        let span = open.to(self.expect_graph_subquery_close()?);
        Ok(Box::new(Query::bare(
            graph_query_body(graph, block, span),
            span,
        )))
    }

    /// Parses the `{ ... }` of an `EXISTS` at `start`: a graph pattern, linear operators
    /// without a `RETURN`, or a graph query.
    pub(in crate::parser) fn parse_exists_graph_subquery(
        &mut self,
        start: Span,
        hint: Option<Box<Hint>>,
    ) -> Result<Expr> {
        let open = self.expect(TokenKind::LBrace)?;
        let graph = self.parse_optional_graph_name()?;
        let is_pattern = !self.graph_operation_block_starts_at(0) || self.at_nth(1, TokenKind::Eq);
        let (body, query_span) = if is_pattern {
            let pattern = self.recurse(Self::parse_graph_pattern)?;
            let span = start.to(self.expect(TokenKind::RBrace)?);
            let query = GqlGraphPatternQuery {
                graph,
                pattern,
                span,
            };
            (QueryBody::GqlGraphPattern(Box::new(query)), span)
        } else {
            let operators = self.recurse(|p| p.parse_graph_linear_operators(Vec::new()))?;
            if !operators.is_empty() && self.at(TokenKind::RBrace) {
                let span = start.to(self.bump());
                let ops = gql_operator_list(operators);
                let query = GqlLinearOpsQuery { graph, ops, span };
                (QueryBody::GqlLinearOps(Box::new(query)), span)
            } else {
                let block = self.recurse(|p| p.parse_graph_operation_block(operators))?;
                let span = open.to(self.expect_graph_subquery_close()?);
                (graph_query_body(graph, block, span), span)
            }
        };
        Ok(Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Exists,
            hint,
            query: Box::new(Query::bare(body, query_span)),
            span: start.to(query_span),
        })
    }

    fn parse_optional_graph_name(&mut self) -> Result<Option<PathExpression>> {
        let has_name = self.at(kw::GRAPH) && !self.at_nth(1, TokenKind::Eq);
        self.parse_if(has_name, |p| {
            p.bump();
            p.parse_path_expression()
        })
    }

    fn expect_graph_subquery_close(&mut self) -> Result<Span> {
        if !self.at(TokenKind::RBrace) {
            return Err(self.expected_one_of(&["}", "NEXT"]));
        }
        Ok(self.bump())
    }
}
