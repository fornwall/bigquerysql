use crate::ast::{
    Expr, GqlGraphPatternQuery, GqlLinearOpsQuery, GqlOperatorList, GqlQuery, GraphPattern,
    GraphTableBody, GraphTableQuery, Hint, PathExpression, Query, QueryBody, SubqueryModifier,
};
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::query::ParsedQuery;

pub(super) fn graph_subquery_query<Q: ParsedQuery>(
    graph: Option<PathExpression>,
    block: GqlOperatorList,
    span: Span,
) -> Q {
    Q::built(Query::bare(
        QueryBody::Gql(Box::new(GqlQuery {
            graph_table: GraphTableQuery {
                graph,
                body: GraphTableBody::Block(block),
                alias: None,
                postfix: Vec::new(),
                span,
            },
            span,
        })),
        span,
    ))
}

fn exists_subquery(hint: Option<Box<Hint>>, query: Box<Query>, span: Span) -> Expr {
    Expr::ExpressionSubquery {
        modifier: SubqueryModifier::Exists,
        hint,
        query,
        span,
    }
}

fn exists_pattern_subquery(
    hint: Option<Box<Hint>>,
    graph: Option<PathExpression>,
    pattern: GraphPattern,
    span: Span,
) -> Expr {
    let body = QueryBody::GqlGraphPattern(Box::new(GqlGraphPatternQuery {
        graph,
        pattern,
        span,
    }));
    exists_subquery(hint, Box::new(Query::bare(body, span)), span)
}

fn exists_linear_subquery(
    hint: Option<Box<Hint>>,
    graph: Option<PathExpression>,
    ops: GqlOperatorList,
    span: Span,
) -> Expr {
    let body = QueryBody::GqlLinearOps(Box::new(GqlLinearOpsQuery { graph, ops, span }));
    exists_subquery(hint, Box::new(Query::bare(body, span)), span)
}

impl Parser<'_> {
    pub(in crate::parser) fn parse_braced_graph_subquery(&mut self) -> Result<Box<Query>> {
        let open = self.expect_token(&TokenKind::LBrace)?;
        let graph = self.parse_graph_subquery_name_prefix()?;
        self.require_graph_operation_block()?;
        let block = self.recurse(|p| p.parse_graph_operation_block(Vec::new(), false))?;
        let close = self.expect_graph_subquery_close()?;
        Ok(graph_subquery_query(graph, block, open.to(close)))
    }

    pub(in crate::parser) fn parse_exists_graph_subquery(
        &mut self,
        start: Span,
        hint: Option<Box<Hint>>,
    ) -> Result<Expr> {
        let open = self.expect_token(&TokenKind::LBrace)?;
        let graph = self.parse_graph_subquery_name_prefix()?;
        if !self.at_graph_operator_word() {
            let pattern = self.recurse(Self::parse_graph_pattern)?;
            let close = self.expect_token(&TokenKind::RBrace)?;
            let span = start.to(close);
            return Ok(exists_pattern_subquery(hint, graph, pattern, span));
        }
        let ops = self.recurse(|p| p.parse_graph_linear_operator_list(Vec::new()))?;
        if !ops.is_empty() && self.at_token(&TokenKind::RBrace) {
            let close = self.bump();
            let span = start.to(close);
            let ops = Self::gql_operator_list(ops);
            return Ok(exists_linear_subquery(hint, graph, ops, span));
        }
        let block = self.recurse(|p| p.parse_graph_operation_block(ops, true))?;
        let close = self.expect_graph_subquery_close()?;
        let query = graph_subquery_query(graph, block, open.to(close));
        Ok(exists_subquery(hint, query, start.to(close)))
    }

    fn parse_graph_subquery_name_prefix(&mut self) -> Result<Option<PathExpression>> {
        if !self.at_word(kw!("graph")) || self.peek_token(1, &TokenKind::Eq) {
            return Ok(None);
        }
        self.bump();
        Ok(Some(self.parse_path_expression()?))
    }

    fn at_graph_operator_word(&self) -> bool {
        self.at_graph_operation_block() && !self.peek_token(1, &TokenKind::Eq)
    }

    fn expect_graph_subquery_close(&mut self) -> Result<Span> {
        if !self.at_token(&TokenKind::RBrace) {
            return Err(
                self.expected_one_of(&[Expectation::Token("}"), Expectation::Keyword("next")])
            );
        }
        Ok(self.bump())
    }
}
