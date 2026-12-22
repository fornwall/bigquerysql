use super::{
    AnalyticContext, Analyzer, CorrelationScope, ExprContext, NameList, NamedColumn, Scope, join,
    pipe, scope, select::select_as, set_op, wrap_in_order_by, wrap_in_with,
};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use std::rc::Rc;

pub(super) enum QueryNames {
    Columns(Vec<NamedColumn>),
    Scope(Scope),
}

impl QueryNames {
    pub(super) fn into_columns(self) -> Vec<NamedColumn> {
        match self {
            Self::Columns(columns) => columns,
            Self::Scope(scope) => Rc::unwrap_or_clone(scope.columns).into_entries(),
        }
    }

    fn into_scope(self, correlation: Option<Rc<CorrelationScope>>) -> Scope {
        match self {
            Self::Columns(columns) => pipe::input_scope(columns).correlated_by(correlation),
            Self::Scope(scope) => scope,
        }
    }
}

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
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.resolve_query_in(query, alias, QueryRole::Nested)
    }

    pub(super) fn resolve_statement_query(
        &mut self,
        query: &ast::Query,
        alias: &str,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.resolve_query_in(query, alias, QueryRole::Statement)
    }

    pub(super) fn resolve_query_in(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.resolve_query_names(query, alias, role, &query.pipe_operators)
            .map(|(scan, names)| (scan, names.into_columns()))
    }

    /// Resolves `query` followed by `operators`, the query's own pipe operators or a leading
    /// part of them.
    pub(super) fn resolve_query_names(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, QueryNames)> {
        self.enclosed(
            |enclosing| {
                enclosing.expression_subquery = role == QueryRole::ExpressionSubquery;
                if let Some(select) = query.as_select() {
                    enclosing.select_query = Some(select.span);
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
    ) -> Result<(r::Scan, QueryNames)> {
        let named_subquery_count = self.named_subquery_count();
        let resolved = self
            .resolve_with_clause(query.with_clause.as_deref(), role == QueryRole::Statement)
            .and_then(|entries| {
                self.resolve_query_after_with(query, alias, operators)
                    .map(|resolved| (entries, resolved))
            });
        self.pop_named_subqueries(self.named_subquery_count() - named_subquery_count);
        let (entries, (scan, names)) = resolved?;
        if entries.is_empty() {
            return Ok((scan, names));
        }
        let recursive = query
            .with_clause
            .as_ref()
            .is_some_and(|with| with.recursive);
        Ok((wrap_in_with(scan, entries, recursive), names))
    }

    fn resolve_query_after_with(
        &mut self,
        query: &ast::Query,
        alias: &str,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, QueryNames)> {
        let (scan, names) = self.resolve_query_expr(query, alias)?;
        if operators.is_empty() {
            return Ok((scan, names));
        }
        let scope = names.into_scope(self.correlation.clone());
        self.resolve_pipe_operators(scan, scope, operators)
            .map(|(scan, scope)| (scan, QueryNames::Scope(scope)))
    }

    pub(super) fn resolve_aliased_query_expression(
        &mut self,
        aliased: &ast::AliasedQueryExpression,
    ) -> Result<(r::Scan, Scope)> {
        let alias = &aliased.alias.name.name;
        let (scan, names) = self.resolve_query_names(
            &aliased.query,
            alias,
            QueryRole::Nested,
            &aliased.query.pipe_operators,
        )?;
        let scope = names.into_scope(self.correlation.clone());
        let value_table = select_as::is_value_table(&scope.columns);
        let mut columns = Rc::unwrap_or_clone(scope.columns).into_entries();
        if !value_table {
            for column in &mut columns {
                column.has_implicit_value_table_fields = false;
            }
        }
        let mut scope = join::operand_scope(
            alias.clone(),
            columns,
            Rc::unwrap_or_clone(scope.pseudo_columns).into_entries(),
        )
        .correlated_by(self.correlation.clone());
        if !value_table
            && scope
                .columns
                .iter()
                .any(|column| !column.excluded_field_names.is_empty())
        {
            let range_columns = Rc::make_mut(&mut scope.range_vars).columns_mut(0);
            *range_columns = Rc::new(NameList::new(
                range_columns
                    .iter()
                    .cloned()
                    .map(|mut column| {
                        column.excluded_field_names = scope::no_field_exclusions();
                        column
                    })
                    .collect(),
            ));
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

    fn resolve_query_expr(
        &mut self,
        query: &ast::Query,
        alias: &str,
    ) -> Result<(r::Scan, QueryNames)> {
        let columns = |(scan, columns)| (scan, QueryNames::Columns(columns));
        let (scan, scope) = match &query.body {
            ast::QueryBody::Primary(ast::QueryPrimary::Select(select)) => {
                let order_by = query.order_by.as_deref();
                let limit_offset = query.limit_offset.as_deref();
                return self
                    .resolve_select(select, order_by, limit_offset, alias, query.is_pivot_input)
                    .map(columns);
            }
            ast::QueryBody::Gql(gql) => {
                return self.resolve_graph_table(&gql.graph_table).map(columns);
            }
            ast::QueryBody::GqlGraphPattern(gql) => {
                return self.resolve_graph_pattern_exists_subquery(gql).map(columns);
            }
            ast::QueryBody::GqlLinearOps(gql) => {
                return self.resolve_graph_linear_exists_subquery(gql).map(columns);
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Table { table, .. })
            | ast::QueryBody::Table(table) => return Err(set_op::table_statement_error(table)),
            ast::QueryBody::Primary(ast::QueryPrimary::Parenthesized(inner)) => {
                let inner = &inner.query;
                let (scan, names) = self.resolve_query_names(
                    inner,
                    alias,
                    QueryRole::Nested,
                    &inner.pipe_operators,
                )?;
                (scan, names.into_scope(self.correlation.clone()))
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Aliased(aliased)) => {
                self.resolve_aliased_query_expression(aliased)?
            }
            ast::QueryBody::SetOperation(op) => self.resolve_set_operation(op)?,
            ast::QueryBody::From(from_query) => self.resolve_from(&from_query.from_clause)?,
        };
        let scan = self.resolve_query_order_by_and_limit(scan, &scope, query)?;
        Ok((scan, QueryNames::Scope(scope)))
    }
}
