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
        self.resolve_query_names_in(query, alias, role)
            .map(|(scan, names)| (scan, names.into_columns()))
    }

    fn resolve_query_names_in(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
    ) -> Result<(r::Scan, QueryNames)> {
        self.resolve_query_names_with_pipes(query, alias, role, &query.pipe_operators)
    }

    pub(super) fn resolve_query_names_with_pipes(
        &mut self,
        query: &ast::Query,
        alias: &str,
        role: QueryRole,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, QueryNames)> {
        self.enclosed(
            |enclosure| enclosure.expression_subquery = role == QueryRole::ExpressionSubquery,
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

    fn resolve_from_query(
        &mut self,
        from_query: &ast::FromQuery,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
    ) -> Result<(r::Scan, Scope)> {
        debug_assert!(
            order_by.is_none() && limit_offset.is_none(),
            "the parser must reject ORDER BY and LIMIT after a standalone FROM query"
        );
        self.resolve_from(&from_query.from_clause)
    }

    pub(super) fn resolve_aliased_query_expression(
        &mut self,
        aliased: &ast::AliasedQueryExpression,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
    ) -> Result<(r::Scan, Scope)> {
        let alias = &aliased.alias.name.name;
        let (scan, names) =
            self.resolve_query_names_in(&aliased.query, alias, QueryRole::Nested)?;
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
        let scan = self.resolve_query_order_by_and_limit(scan, &scope, order_by, limit_offset)?;
        Ok((scan, scope))
    }

    pub(super) fn resolve_query_order_by_and_limit(
        &mut self,
        mut scan: r::Scan,
        scope: &Scope,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
    ) -> Result<r::Scan> {
        if let Some(order_by) = order_by {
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
        if let Some(limit_offset) = limit_offset {
            let outer = Scope::empty().correlated_by(self.correlation.clone());
            scan = self.resolve_limit_offset_scan(scan, limit_offset, &outer)?;
        }
        Ok(scan)
    }

    fn resolve_parenthesized_query(
        &mut self,
        query: &ast::Query,
        inner: &ast::Query,
        alias: &str,
    ) -> Result<(r::Scan, QueryNames)> {
        let (scan, names) = self.resolve_query_names_in(inner, alias, QueryRole::Nested)?;
        if query.order_by.is_none() && query.limit_offset.is_none() {
            return Ok((scan, names));
        }
        let scope = names.into_scope(self.correlation.clone());
        let scan = self.resolve_query_order_by_and_limit(
            scan,
            &scope,
            query.order_by.as_deref(),
            query.limit_offset.as_deref(),
        )?;
        Ok((scan, QueryNames::Scope(scope)))
    }

    fn resolve_query_expr(
        &mut self,
        query: &ast::Query,
        alias: &str,
    ) -> Result<(r::Scan, QueryNames)> {
        let (scan, namelist) = match &query.body {
            ast::QueryBody::Primary(ast::QueryPrimary::Select(select)) => self.resolve_select(
                select,
                query.order_by.as_deref(),
                query.limit_offset.as_deref(),
                alias,
                query.is_pivot_input,
            ),
            ast::QueryBody::Primary(ast::QueryPrimary::Parenthesized(inner)) => {
                return self.resolve_parenthesized_query(query, &inner.query, alias);
            }
            ast::QueryBody::SetOperation(op) => self.resolve_set_operation(
                op,
                query.order_by.as_deref(),
                query.limit_offset.as_deref(),
            ),
            ast::QueryBody::From(from_query) => {
                return self
                    .resolve_from_query(
                        from_query,
                        query.order_by.as_deref(),
                        query.limit_offset.as_deref(),
                    )
                    .map(|(scan, scope)| (scan, QueryNames::Scope(scope)));
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Table(table))
            | ast::QueryBody::Table(table) => {
                return Err(set_op::reject_table_statement(table));
            }
            ast::QueryBody::Primary(ast::QueryPrimary::Aliased(aliased)) => {
                return self
                    .resolve_aliased_query_expression(
                        aliased,
                        query.order_by.as_deref(),
                        query.limit_offset.as_deref(),
                    )
                    .map(|(scan, scope)| (scan, QueryNames::Scope(scope)));
            }
            ast::QueryBody::Gql(gql) => self.resolve_graph_table_frontier(&gql.graph_table),
            ast::QueryBody::GqlGraphPattern(gql) => self.resolve_graph_pattern_exists_subquery(gql),
            ast::QueryBody::GqlLinearOps(gql) => self.resolve_graph_linear_exists_subquery(gql),
        }?;
        Ok((scan, QueryNames::Columns(namelist)))
    }
}
