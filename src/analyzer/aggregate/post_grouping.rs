use super::*;
use crate::analyzer::expr::subquery::{for_each_column_reference, parameter_list, sort_parameters};
use crate::analyzer::prune::referenced_column_ids;
use crate::analyzer::scope::{RangeVariable, shared_names};
use crate::analyzer::select::ResolutionTrace;
use crate::analyzer::{NamedColumn, SelectKind};
use crate::ast::visit::Node;
use crate::resolved::visit::{NodeMut, Visitable as _, VisitableMut as _};
use std::ops::Range;

/// A read of the rows of a query by its select list, for which a grouping has to have a key.
pub(crate) struct RowRead {
    /// How many queries are around the one whose rows it reads.
    level: usize,
    /// The column, or that of a GROUPING call, which has to name a key; `None` for a table alias,
    /// which is no key.
    column: Option<usize>,
    /// The names after that of the column.
    fields: Vec<ast::Identifier>,
}

/// The rows of the query that has a column, at the stage at which an expression reads it.
pub(crate) enum Rows<'a> {
    Ungrouped,
    /// Read by the select list of the query that has `level` queries around it, before it is known
    /// whether that groups them.
    Undecided {
        level: usize,
    },
    Grouped(&'a Aggregation),
}

impl Aggregation {
    fn has_key_for(&self, read: &RowRead) -> bool {
        read.column.is_some_and(|id| {
            self.grouped.contains_key(&id) || self.grouped_path_prefix(id, &read.fields).is_some()
        })
    }

    /// The key that takes the place of `expr`, a field of a column that is no key.
    fn grouped_field(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        if self.grouped_paths.is_empty() {
            return None;
        }
        let (column, names) = field_path(expr)?;
        let mut paths = self.grouped_paths.iter();
        let (.., key) = paths.find(|(base, path, _)| {
            *base == column.id && path.len() == names.len() && starts_with_names(&names, path)
        })?;
        (!self.grouped.contains_key(&column.id)).then_some(key)
    }

    /// Makes `expr` read the keys in place of the rows, of which it reads nothing else.
    pub(crate) fn read_keys(&self, expr: &mut r::Expr) {
        let mut replaces_a_field = false;
        // `s.a.b` comes before the `s.a` in it, so that the longest path is replaced.
        expr.for_each_node_mut(|node| {
            if let NodeMut::Expr(expr) = node
                && let Some(key) = self.grouped_field(expr)
                && let Some(&r::Expr::ColumnRef { is_correlated, .. }) = field_path_root(expr)
            {
                let column = key.clone();
                **expr = r::Expr::ColumnRef {
                    column,
                    is_correlated,
                };
                replaces_a_field = true;
            }
            for_each_column_reference(node, &mut |column, _| {
                if let Some(key) = self.grouped.get(&column.id) {
                    column.clone_from(key);
                }
            });
            if let Some((parameters, _)) = parameter_list(node) {
                sort_parameters(parameters);
            }
        });
        if !replaces_a_field {
            return;
        }
        // The parameters still name the columns whose fields the keys replaced.
        expr.for_each_node_mut(|node| {
            let Some((parameters, subquery)) = parameter_list(node) else {
                return;
            };
            let paths = &self.grouped_paths;
            let has_grouped_field =
                |read: &r::KeyColumnRef| paths.iter().any(|(base, ..)| *base == read.column.id);
            let Some(at) = parameters.iter().position(has_grouped_field) else {
                return;
            };
            let is_correlated = parameters[at].is_correlated;
            parameters.retain(|read| !has_grouped_field(read));
            let mut read = ColumnIdSet::default();
            referenced_column_ids(subquery.as_node(), &mut read);
            let keys = paths.iter().map(|(.., key)| key);
            let keys = keys.filter(|key| read.contains(key.id));
            parameters.extend(keys.map(|key| r::KeyColumnRef {
                column: key.clone(),
                is_correlated,
            }));
            sort_parameters(parameters);
        });
    }
}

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
        let mut add = |of: CallKinds| {
            calls.aggregate |= of.aggregate;
            calls.analytic |= of.analytic;
        };
        // The subquery that flattens a path reads what the path's subscripts call.
        if let r::Expr::SubqueryExpr(subquery) = expr {
            let parameters = subquery.parameter_list.iter();
            parameters.for_each(|parameter| add(self.column_calls(&parameter.column)));
        }
        any_operand(expr, &mut |operand| {
            add(self.expr_calls(operand));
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
        validate_aggregate_and_analytic_support(calls, false, name, &self.expr_context, at)
    }

    /// `item`, which read the rows, as it reads the groups.
    pub(crate) fn select_item_after_grouping(
        &mut self,
        index: usize,
        item: &mut SelectItem<'_>,
        kind: SelectKind,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let grouping = self.aggregation();
        if let Some(key) = grouping.select_item_keys.get(&index) {
            return Ok(r::Expr::local_column_ref(key.clone()));
        }
        let context = || ExprContext {
            clause: kind.clause_after_grouping(),
            ..kind.expr_context()
        };
        let Some((written, trace)) = item.written() else {
            let (column, name) = match &item.resolved {
                r::Expr::ColumnRef { column, .. } => (Some(column), &column.name),
                _ => (None, &item.name),
            };
            let Some(key) = column.and_then(|column| grouping.grouped.get(&column.id)) else {
                let is_a_key = |at| grouping.select_item_keys.contains_key(&at);
                if let Some(source) = item.dot_star_source()
                    && !self.reads_only_keys(&source.trace)
                    && !source.items.clone().any(is_a_key)
                {
                    return Err(self.refused_read_error(context(), source.ast, scope));
                }
                reject!(
                    item.span(),
                    "Star expansion expression references column {name} which is neither grouped \
                     nor aggregated"
                );
            };
            return Ok(r::Expr::local_column_ref(key.clone()));
        };
        if !self.reads_only_keys(trace) {
            // The column of the GROUP BY expression stands in for an item that does not resolve on
            // its own.
            if let Some(key) = grouping.expression_key(&item.resolved) {
                return Ok(r::Expr::local_column_ref(key.clone()));
            }
            return Err(self.refused_read_error(context(), written, scope));
        }
        let mut expr = match grouping.precomputed_definition(&item.resolved) {
            Some(definition) => {
                let definition = definition.clone();
                self.with_columns_of_its_own(definition, trace.column_ids.clone())
            }
            None => item.take_resolved(),
        };
        self.aggregation().read_keys(&mut expr);
        Ok(expr)
    }

    /// Whether each row read of `trace` has a key.
    pub(crate) fn reads_only_keys(&self, trace: &ResolutionTrace) -> bool {
        let (level, grouping) = (self.enclosing_queries.len(), self.aggregation());
        let mut reads = self.row_reads[trace.reads.clone()].iter();
        reads.all(|read| read.level != level || grouping.has_key_for(read))
    }

    /// The error of `expr`, which reads what it may not: resolving it after the select list gives
    /// it.
    pub(crate) fn refused_read_error(
        &mut self,
        mut context: ExprContext,
        expr: &ast::Expr,
        scope: &Scope,
    ) -> Error {
        context.stage = self.stage_after_select_list();
        self.reset_analytic();
        if let Some(aggregation) = &mut self.block.aggregation {
            // A GROUPING call that found no key among those of the GROUP BY is an error at once.
            aggregation.has_group_by = true;
        }
        // `expect_err` would link the `Debug` of the resolved tree.
        let Err(error) = self.resolve_expr_in(context, expr, scope) else {
            panic!("a read that was refused is an error");
        };
        error
    }

    /// `copy` of an expression that made the columns `ids`, with new ones in their place, and new
    /// names for its WITH entries.
    fn with_columns_of_its_own(&mut self, mut copy: r::Expr, ids: Range<usize>) -> r::Expr {
        if ids.is_empty() {
            return copy;
        }
        let offset = self.next_column_id - ids.start;
        self.next_column_id += ids.len();
        for id in ids.clone() {
            if self.recorded_column_access.contains(id) {
                self.recorded_column_access.insert(id + offset);
            }
        }
        copy.map_column_ids(|id| if ids.contains(&id) { id + offset } else { id });
        self.with_clauses.rename_entries(&mut copy);
        copy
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
        let scope = scope.with_select_aliases(columns);
        let mut distinct = Aggregation {
            pre_scope: scope.clone(),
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
            analyzer.resolve_order_by(order_by, &scope, columns, ordinals)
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
            let computed = self.compute_column(PRE_GROUP_BY_PRODUCER, name, item.take_resolved());
            item.resolved = r::Expr::local_column_ref(computed.column.clone());
            self.recorded_column_access.insert(computed.column.id);
            self.aggregation_mut().pre_aggregate_list.push(computed);
        }
    }

    /// The scope of the aggregate arguments in the clauses after the select list, which may read
    /// its aliases.
    pub(crate) fn aggregate_argument_scope(&self, items: &[SelectItem<'_>]) -> Scope {
        let mut aliases = Vec::with_capacity(items.len());
        let mut name_errors = Vec::new();
        let names = Names::new(items);
        for item in items {
            let name = &item.name;
            if let r::Expr::ColumnRef { column, .. } = &item.resolved {
                aliases.push(NamedColumn::explicit(Arc::clone(name), column.clone()));
            }
            let calls = self.select_item_calls(item);
            let message = if !calls.any() {
                continue;
            } else if names.positions(name).nth(1).is_some() {
                format!("Column name {name} is ambiguous").into()
            } else if calls.aggregate {
                "Aggregations of aggregations are not allowed".into()
            } else {
                "Analytic functions cannot be arguments to aggregate functions".into()
            };
            name_errors.push((name.to_string(), message));
        }
        Scope {
            select_aliases: shared_names(aliases),
            name_errors: Rc::new(name_errors),
            ..self.aggregation().pre_scope.clone()
        }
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

    /// What the expression being resolved reads of `column`.
    pub(crate) fn rows_of(&self, column: &r::ResolvedColumn) -> Rows<'_> {
        let level = self.enclosing_queries.len();
        let (level, stage, aggregation) = if self.is_correlated_column(column) {
            let mut queries = self.enclosing_queries.iter();
            let Some(level) = queries.rposition(|query| query.scope.holds(column)) else {
                return Rows::Ungrouped;
            };
            let query = &self.enclosing_queries[level];
            (level, query.stage, query.block.aggregation.as_deref())
        } else {
            (level, self.expr_context.stage, self.open_aggregation())
        };
        match (stage, aggregation) {
            (Stage::SelectList, _) => Rows::Undecided { level },
            (Stage::AfterGrouping | Stage::AfterDistinct, Some(grouping)) => {
                Rows::Grouped(grouping)
            }
            _ => Rows::Ungrouped,
        }
    }

    pub(super) fn note_row_read(
        &mut self,
        level: usize,
        column: Option<&r::ResolvedColumn>,
        fields: &[ast::Identifier],
    ) {
        self.row_reads.push(RowRead {
            level,
            column: column.map(|column| column.id),
            fields: fields.to_vec(),
        });
    }

    /// Whether `range_var` is a table alias whose columns a grouping replaced.
    pub(crate) fn is_grouped_table_alias(&mut self, range_var: &RangeVariable) -> bool {
        let Some(named) = range_var.all_columns().next() else {
            return false;
        };
        if range_var.value_table().is_some() {
            return false;
        }
        match self.rows_of(&named.column) {
            Rows::Ungrouped => false,
            Rows::Undecided { level } => {
                self.note_row_read(level, None, &[]);
                false
            }
            Rows::Grouped(_) => true,
        }
    }

    /// What the first `read` names of `path` stand for, and how many names that takes: `column`
    /// or, after a grouping, the key that is the column or a field of it that `path` reads. An
    /// error puts `noun` before a path of one name.
    pub(crate) fn column_or_group_key(
        &mut self,
        column: &r::ResolvedColumn,
        path: &ast::PathExpression,
        read: usize,
        noun: &str,
        at: Span,
    ) -> Result<(r::Expr, usize)> {
        let grouping = match self.rows_of(column) {
            Rows::Grouped(grouping) if !grouping.produces(column.id) => grouping,
            Rows::Undecided { level } => {
                self.note_row_read(level, Some(column), &path.names[read..]);
                return Ok((self.column_ref(column), read));
            }
            _ => return Ok((self.column_ref(column), read)),
        };
        if let Some(key) = grouping.grouped.get(&column.id) {
            return Ok((self.column_ref(key), read));
        }
        if let Some((key, fields)) = grouping.grouped_path_prefix(column.id, &path.names[read..]) {
            return Ok((self.column_ref(key), read + fields));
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
