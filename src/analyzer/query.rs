use super::index::Names;
use super::{
    AnalyticContext, Analyzer, ExprContext, NamedColumn, Scope, TableNames, set_op, shared_names,
    wrap_in_order_by, wrap_in_with,
};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QueryRole {
    Statement,
    ExpressionSubquery,
    Nested,
}

impl Analyzer<'_> {
    pub(super) fn resolve_query(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
    ) -> Result<(r::Scan, Scope)> {
        self.resolve_query_with_operators(query, alias, role, &query.pipe_operators)
    }

    /// Resolves `query` followed by `operators`, the query's own pipe operators or a leading
    /// part of them.
    pub(super) fn resolve_query_with_operators(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        self.enclosed(
            |enclosing| {
                enclosing.expression_subquery = role == QueryRole::ExpressionSubquery;
                if query.ends_in_projection() {
                    enclosing.projecting_query = Some(query.span);
                }
            },
            |analyzer| {
                if query.with_clause.is_some() {
                    analyzer.resolve_query_body(query, alias, role, operators)
                } else if operators.is_empty() {
                    analyzer.resolve_query_expr(query, alias)
                } else {
                    analyzer.resolve_query_after_with(query, alias, operators)
                }
            },
        )
    }

    fn resolve_query_body(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        let named_subquery_count = self.named_subquery_count();
        let resolved = self
            .resolve_with_clause(query.with_clause.as_deref(), role == QueryRole::Statement)
            .and_then(|entries| {
                self.resolve_query_after_with(query, alias, operators)
                    .map(|resolved| (entries, resolved))
            });
        self.pop_named_subqueries(self.named_subquery_count() - named_subquery_count);
        let (entries, (scan, scope)) = resolved?;
        if entries.is_empty() {
            return Ok((scan, scope));
        }
        let recursive = query
            .with_clause
            .as_ref()
            .is_some_and(|with| with.recursive);
        Ok((wrap_in_with(scan, entries, recursive), scope))
    }

    fn resolve_query_after_with(
        &mut self,
        query: &ast::Query,
        alias: &str,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        let (scan, scope) = self.resolve_query_expr(query, alias)?;
        self.resolve_pipe_operators(scan, scope, operators)
    }

    pub(super) fn resolve_aliased_query_expression(
        &mut self,
        aliased: &ast::AliasedQueryExpression,
    ) -> Result<(r::Scan, Scope)> {
        let alias = &aliased.alias.name.name;
        let (scan, mut scope) = self.resolve_query(&aliased.query, alias, QueryRole::Nested)?;
        let value_table = scope.columns.is_value_table();
        if !value_table {
            scope.columns = shared_names(scope.columns.iter().map(|column| NamedColumn {
                has_implicit_value_table_fields: false,
                ..column.clone()
            }));
        }
        let names = TableNames {
            columns: scope.columns,
            pseudo_columns: scope.pseudo_columns,
        };
        let mut scope = self.operand_scope(Some(alias.clone()), names);
        if !value_table
            && scope
                .columns
                .iter()
                .any(|column| !column.excluded_field_names.is_empty())
        {
            let mut range = scope.range_vars[0].clone();
            range.columns = shared_names(range.columns.iter().map(|column| NamedColumn {
                excluded_field_names: Vec::new(),
                ..column.clone()
            }));
            scope.range_vars = Rc::new(Names::new(vec![range]));
        }
        Ok((scan, scope))
    }

    fn resolve_query_order_by_and_limit(
        &mut self,
        mut scan: r::Scan,
        scope: &Scope,
        query: &ast::Query,
    ) -> Result<r::Scan> {
        if let Some(order_by) = &query.order_by {
            let clause = "ORDER BY clause after set operation";
            self.begin_analytic();
            self.disable_named_windows(clause);
            let context = ExprContext {
                clause,
                analytic: AnalyticContext::Allowed,
                ..ExprContext::default()
            };
            let keys = self.in_context(context, |analyzer| {
                analyzer.resolve_order_by_keys(
                    order_by,
                    scope,
                    &scope.columns,
                    super::OrderByOrdinals::Allowed,
                )
            })?;
            scan = self.finish_analytic(scan)?;
            let mut plan = self.finish_order_by(order_by, &scope.columns, keys, Vec::new())?;
            plan.hints = self.resolve_hint(order_by.hint.as_ref())?;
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
                self.resolve_query(&inner.query, alias, QueryRole::Nested)?
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Aliased(aliased)) => {
                self.resolve_aliased_query_expression(aliased)?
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
