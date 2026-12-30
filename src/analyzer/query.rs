use super::{Analyzer, ExprContext, Scope, set_op, wrap_in_order_by, wrap_in_with};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(super) fn resolve_query(
        &mut self,
        query: &ast::Query,
        alias: &str,
    ) -> Result<(r::Scan, Scope)> {
        self.resolve_query_with_operators(query, alias, &query.pipe_operators)
    }

    /// Resolves `query` followed by `operators`, the query's own pipe operators or a leading
    /// part of them.
    pub(super) fn resolve_query_with_operators(
        &mut self,
        query: &ast::Query,
        alias: &str,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        self.enclosed(
            |enclosing| {
                if query.ends_in_projection() {
                    enclosing.projecting_query = Some(query.span);
                }
            },
            |analyzer| {
                let outer_count = analyzer.with_clauses.subqueries.len();
                let resolved = analyzer.resolve_query_body(query, alias, operators);
                analyzer.with_clauses.subqueries.truncate(outer_count);
                resolved
            },
        )
    }

    fn resolve_query_body(
        &mut self,
        query: &ast::Query,
        alias: &str,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        let with = query.with_clause.as_deref();
        let entries = self.resolve_with_clause(with)?;
        let (scan, scope) = self.resolve_query_expr(query, alias)?;
        let (scan, scope) = self.resolve_pipe_operators(scan, scope, operators)?;
        Ok((wrap_in_with(scan, with, entries), scope))
    }

    pub(super) fn resolve_aliased_query(
        &mut self,
        aliased: &ast::AliasedQueryExpression,
    ) -> Result<(r::Scan, Scope)> {
        let alias = &aliased.alias.name.name;
        let (scan, scope) = self.resolve_query(&aliased.query, alias)?;
        Ok((scan, self.aliased_scope(alias, scope)))
    }

    fn resolve_query_order_by_and_limit(
        &mut self,
        mut scan: r::Scan,
        scope: &Scope,
        query: &ast::Query,
    ) -> Result<r::Scan> {
        if let Some(order_by) = &query.order_by {
            let context = ExprContext::with_inline_windows("ORDER BY clause after set operation");
            let (names, ordinals) = (&scope.columns, super::OrderByOrdinals::Allowed);
            let keys = self.in_context(context, |a| {
                a.resolve_order_by_keys(order_by, scope, ordinals)
            })?;
            // As in GoogleSQL, the columns of the window keys come before those of the sort keys.
            scan = self.finish_analytic(scan)?;
            let plan = self.finish_order_by(order_by, names, keys)?;
            let column_list = scan.column_list().to_vec();
            scan = wrap_in_order_by(scan, plan, column_list);
        }
        if let Some(limit_offset) = &query.limit_offset {
            scan = self.resolve_limit_offset_scan(scan, limit_offset)?;
        }
        Ok(scan)
    }

    fn resolve_query_expr(&mut self, query: &ast::Query, alias: &str) -> Result<(r::Scan, Scope)> {
        let (scan, scope) = match &query.body {
            ast::QueryBody::Primary(ast::QueryPrimary::Select(select)) => {
                let order_by = query.order_by.as_deref();
                let limit_offset = query.limit_offset.as_deref();
                return self.resolve_select(
                    select,
                    order_by,
                    limit_offset,
                    alias,
                    query.is_pivot_input,
                );
            }
            ast::QueryBody::Gql(gql) => return self.resolve_graph_table(&gql.graph_table),
            ast::QueryBody::GqlGraphPattern(gql) => {
                return self.resolve_graph_pattern_exists_subquery(gql);
            }
            ast::QueryBody::GqlLinearOps(gql) => {
                return self.resolve_graph_linear_exists_subquery(gql);
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Table { table, .. })
            | ast::QueryBody::Table(table) => return Err(set_op::table_statement_error(table)),
            ast::QueryBody::Primary(ast::QueryPrimary::Parenthesized(inner)) => {
                self.resolve_query(&inner.query, alias)?
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Aliased(aliased)) => {
                self.resolve_aliased_query(aliased)?
            }
            ast::QueryBody::SetOperation(op) => self.resolve_set_operation(op)?,
            ast::QueryBody::From(from_query) => {
                self.resolve_table_expr(&from_query.from_clause.table)?
            }
        };
        let scan = self.resolve_query_order_by_and_limit(scan, &scope, query)?;
        Ok((scan, scope))
    }
}
