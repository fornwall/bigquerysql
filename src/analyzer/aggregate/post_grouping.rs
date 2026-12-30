use super::*;
use crate::analyzer::NamedColumn;
use crate::analyzer::scope::{RangeVariable, shared_names};
use crate::ast::visit::Node;

impl Analyzer<'_> {
    pub(crate) fn select_item_calls(&self, item: &SelectItem<'_>) -> CallKinds {
        match &item.kind {
            SelectItemKind::Expr {
                group_by_modifier_calls: Some(calls),
                ..
            } => *calls,
            _ => self.expr_calls(&item.resolved),
        }
    }

    /// What `expr` calls, itself or through a column it reads.
    pub(crate) fn expr_calls(&self, expr: &r::Expr) -> CallKinds {
        if let r::Expr::ColumnRef { column, .. } = expr {
            return self.column_calls(column);
        }
        let mut calls = CallKinds::default();
        if self.block.aggregate_columns.is_empty() && self.block.analytic_columns.is_empty() {
            return calls;
        }
        any_operand(expr, &mut |operand| {
            let operand = self.expr_calls(operand);
            calls.aggregate |= operand.aggregate;
            calls.analytic |= operand.analytic;
            false
        });
        calls
    }

    pub(crate) fn column_calls(&self, column: &r::ResolvedColumn) -> CallKinds {
        CallKinds {
            aggregate: self.block.aggregate_columns.contains(column.id),
            analytic: self.block.analytic_columns.contains(column.id),
        }
    }

    pub(crate) fn note_column_calls(&mut self, column: &r::ResolvedColumn, calls: CallKinds) {
        if calls.aggregate {
            self.block.aggregate_columns.insert(column.id);
        }
        if calls.analytic {
            self.block.analytic_columns.insert(column.id);
        }
    }

    pub(crate) fn validate_column_for_aggregate_or_analytic_support(
        &self,
        column: &r::ResolvedColumn,
        name: &str,
        at: Span,
    ) -> Result<()> {
        let calls = self.column_calls(column);
        if calls.analytic
            && let AnalyticContext::InAnalyticArgument(at) = self.expr_context.analytic
        {
            reject!(
                at,
                "Analytic function cannot be an argument of another analytic function"
            );
        }
        validate_aggregate_and_analytic_support(calls, false, name, &self.expr_context, at)
    }

    /// Resolves again an item of a list that aggregates or that calls window functions.
    pub(crate) fn second_pass_item(
        &mut self,
        index: usize,
        item: &SelectItem<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some(expr) = self.resolve_dot_star_second_pass(item, scope)? {
            return Ok(expr);
        }
        if let Some(agg) = &self.block.aggregation
            && let Some(column) = agg.select_item_keys.get(&index)
        {
            return Ok(r::Expr::local_column_ref(column.clone()));
        }
        let Some(ast) = item.ast() else {
            if !self.aggregates() {
                return Ok(item.resolved.clone());
            }
            let not_grouped = |name: &str| {
                Err(invalid!(
                    item.span(),
                    "Star expansion expression references column {name} which is neither grouped \
                     nor aggregated"
                ))
            };
            let r::Expr::ColumnRef { column, .. } = &item.resolved else {
                return not_grouped(&item.name);
            };
            return match self.aggregation().grouped.get(&column.id) {
                Some(post) => Ok(r::Expr::local_column_ref(post.clone())),
                None => not_grouped(&column.name),
            };
        };
        let aggregation = self.open_aggregation();
        let key = aggregation.and_then(|agg| agg.expression_key(&item.resolved));
        let Some(key) = key.cloned() else {
            return self.resolve_expr(ast, scope);
        };
        // The column of the GROUP BY expression stands in for an item that does not resolve on
        // its own.
        let outer = std::mem::replace(&mut self.discards_ungrouped_reference_error, true);
        let item = self.resolve_expr(ast, scope);
        self.discards_ungrouped_reference_error = outer;
        Ok(item.unwrap_or_else(|_| r::Expr::local_column_ref(key)))
    }

    pub(crate) fn resolve_ordering_expr(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let error = match self.resolve_expr(expr, scope) {
            Ok(resolved) => return Ok(resolved),
            Err(error) => error,
        };
        // Another try for an expression with a query would double the work at each level of
        // nesting, and no key equals such an expression.
        let mut nodes = Node::Expr(expr).descendants();
        if self.expr_context.stage == Stage::AfterDistinct
            || nodes.any(|node| matches!(node, Node::Query(_)))
        {
            return Err(error);
        }
        let Some(pre_scope) = self.open_aggregation().map(|agg| agg.pre_scope.clone()) else {
            return Err(error);
        };
        let Ok(pre) = self.resolve_expr_in("ORDER BY", expr, &pre_scope) else {
            return Err(error);
        };
        let key = self.aggregation().definition_key(&pre).cloned();
        key.map(r::Expr::local_column_ref).ok_or(error)
    }

    pub(crate) fn resolve_order_by_after_distinct(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        columns: &crate::analyzer::SharedNames,
        sources: Vec<r::Expr>,
        ordinals: crate::analyzer::OrderByOrdinals,
    ) -> Result<crate::analyzer::order_by::OrderByPlan> {
        assert_eq!(sources.len(), columns.len());
        let mut distinct = Aggregation {
            pre_scope: scope.with_select_aliases(columns),
            ..Aggregation::default()
        };
        for (expr, named) in sources.into_iter().zip(columns.iter()) {
            let column = named.column.clone();
            distinct.push_group_key(r::ComputedColumn { column, expr });
        }
        let saved = self.block.aggregation.replace(Box::new(distinct));
        let context = ExprContext {
            clause: "ORDER BY clause",
            stage: Stage::AfterDistinct,
            ..ExprContext::default()
        };
        let result = self.in_context(context, |analyzer| {
            analyzer.resolve_order_by(order_by, scope, columns, ordinals)
        });
        self.block.aggregation = saved;
        result
    }

    pub(crate) fn precompute_before_aggregation(&mut self, items: &mut [SelectItem<'_>]) {
        for item in items {
            if self.block.aggregation.is_none() {
                return;
            }
            if self.select_item_calls(item).any() || is_internal_alias(&item.name) {
                continue;
            }
            if matches!(item.resolved, r::Expr::ColumnRef { .. }) {
                continue;
            }
            let name = Arc::clone(&item.name);
            let null = r::Expr::literal(r::Value::Null, Type::Int64);
            let expr = std::mem::replace(&mut item.resolved, null);
            let computed = self.compute_column(PRE_GROUP_BY_PRODUCER, name, expr);
            item.resolved = r::Expr::local_column_ref(computed.column.clone());
            self.recorded_column_access.insert(computed.column.id);
            self.aggregation_mut().pre_aggregate_list.push(computed);
        }
    }

    /// Lets the aggregate arguments in the clauses after the select list read its aliases.
    pub(crate) fn aggregate_argument_scope(&mut self, items: &[SelectItem<'_>]) {
        let mut aliases: Vec<NamedColumn> = Vec::with_capacity(items.len());
        let mut name_errors = Vec::new();
        let names = Names::new(items);
        for (at, item) in items.iter().enumerate() {
            let name = &item.name;
            if let r::Expr::ColumnRef { column, .. } = &item.resolved {
                aliases.push(NamedColumn::explicit(Arc::clone(name), column.clone()));
            }
            let calls = self.select_item_calls(item);
            let message = if calls.aggregate {
                "Aggregations of aggregations are not allowed"
            } else if calls.analytic {
                "Analytic functions cannot be arguments to aggregate functions"
            } else {
                continue;
            };
            if names.positions(name).eq([at]) {
                name_errors.push((name.to_string(), message.into()));
            }
        }
        let scope = &mut self.aggregation_mut().pre_scope;
        scope.select_aliases = shared_names(aliases);
        scope.name_errors = Rc::new(name_errors);
    }

    pub(crate) fn resolve_having(
        &mut self,
        having: &ast::Having,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let already_aggregating = self.aggregates();
        let context = ExprContext {
            clause: "HAVING clause",
            allows_aggregation: true,
            analytic: AnalyticContext::Forbidden,
            stage: self.stage_after_select_list(),
            ..ExprContext::default()
        };
        let resolved = self.resolve_expr_in(context, &having.expr, scope);

        let predicate = self.coerce_to_bool(resolved?, "HAVING clause", having.expr.span())?;
        if !already_aggregating && self.aggregates() {
            reject!(
                having.expr.span(),
                "The HAVING clause only allows aggregation if GROUP BY or SELECT list aggregation \
                 is present"
            );
        }
        if !self.aggregates() {
            reject!(
                having.expr.span(),
                "The HAVING clause requires GROUP BY or aggregation to be present"
            );
        }
        Ok(predicate)
    }

    pub(crate) fn grouping_rewrite_of(&self, column: &r::ResolvedColumn) -> Option<&Aggregation> {
        if self.is_correlated_column(column) {
            return self.enclosing_grouping_rewrite_of(column);
        }
        let aggregation = self.open_aggregation();
        aggregation.filter(|_| self.expr_context.stage != Stage::BeforeGrouping)
    }

    /// Whether `range_var` is a table alias whose columns a grouping replaced.
    pub(crate) fn is_grouped_table_alias(&self, range_var: &RangeVariable) -> bool {
        range_var.value_table().is_none()
            && range_var
                .all_columns()
                .any(|named| self.grouping_rewrite_of(&named.column).is_some())
    }

    /// What the first `read` names of `path` stand for, and how many names that takes: `column`
    /// or, after a grouping, the key that is the column or a field of it that `path` reads. An
    /// error puts `noun` before a path of one name.
    pub(crate) fn column_or_group_key(
        &self,
        column: &r::ResolvedColumn,
        path: &ast::PathExpression,
        read: usize,
        noun: &str,
        at: Span,
    ) -> Result<(r::Expr, usize)> {
        let grouping = self.grouping_rewrite_of(column);
        let Some(grouping) = grouping.filter(|grouping| !grouping.produces(column.id)) else {
            return Ok((self.column_ref(column), read));
        };
        if let Some(key) = grouping.grouped.get(&column.id) {
            return Ok((self.column_ref(key), read));
        }
        if let Some((key, fields)) = grouping.grouped_path_prefix(column.id, &path.names[read..]) {
            return Ok((self.column_ref(key), read + fields));
        }
        if self.discards_ungrouped_reference_error {
            reject!(at, "");
        }
        Err(invalid!(
            at,
            "{} expression references {}{} which is {}",
            self.expr_context.clause,
            if path.names.len() == 1 { noun } else { "" },
            path.to_sql(),
            self.expr_context.ungrouped_reference_problem()
        ))
    }
}
