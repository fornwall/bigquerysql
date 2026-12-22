use crate::ascii::EqIgnoreCase as _;
use std::rc::Rc;
use std::sync::Arc;

use crate::ascii::NameSet;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{Error, Result};
use crate::resolved as r;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, HorizontalAggregationContext, NameList, NamedColumn,
    Scope, SelectInput, SelectKind, columns_of, project_scan,
    scope::{RangeVariable, is_internal_alias, no_columns},
    wrap_in_filter,
};

mod extended;

use super::{GRAPH_TABLE_PRODUCER, ambiguous_name};

pub(super) struct WorkingTable {
    pub(super) scan: r::Scan,
    pub(super) names: Vec<NamedColumn>,
    pub(super) names_span: crate::Span,
}

impl WorkingTable {
    pub(super) fn single_row(span: crate::Span) -> Self {
        WorkingTable {
            scan: r::Scan::SingleRow,
            names: Vec::new(),
            names_span: span,
        }
    }
}

/// The name of a graph DML operator; BigQuery supports none of them.
fn graph_dml_name(op: &ast::GqlOperator) -> Option<&'static str> {
    match op {
        ast::GqlOperator::Insert(_) => Some("INSERT"),
        ast::GqlOperator::Set(_) => Some("SET"),
        ast::GqlOperator::Remove(_) => Some("REMOVE"),
        ast::GqlOperator::Delete(_) => Some("DELETE"),
        _ => None,
    }
}

/// Each graph DML operator is an error in its turn, after the operators before it resolve.
fn unsupported_graph_dml(op: &ast::GqlOperator) -> Error {
    let name = graph_dml_name(op).expect("a graph DML operator");
    Error::feature_not_enabled(Some(op.span()), format!("Graph {name} is not supported"))
}

/// Checks the order of a linear query's operators, which BigQuery does before resolving any of
/// them. One call keeps the recursive operator-list frame to a single error temporary at
/// opt-level 0.
fn check_operator_order(ops: &[ast::GqlOperator]) -> Result<()> {
    if ops.is_empty() {
        return Err(Error::unsupported("empty GQL operator list"));
    }
    reject_operator_after_update(ops)?;
    reject_order_by_limit_offset(ops)
}

/// Nothing may follow a `SET`, `REMOVE` or `DELETE`; the grammar lets only `RETURN` do so.
fn reject_operator_after_update(ops: &[ast::GqlOperator]) -> Result<()> {
    for (update, next) in ops.iter().zip(&ops[1..]) {
        let name = match graph_dml_name(update) {
            None | Some("INSERT") => continue,
            Some(name) => name,
        };
        let message = match next {
            ast::GqlOperator::Return(_) => {
                format!("RETURN after {name} is not supported in a linear query")
            }
            _ => format!("{name} cannot be followed by other operators in a linear query"),
        };
        return Err(Error::invalid_clause(Some(next.span()), message));
    }
    Ok(())
}

/// Rejects an `ORDER BY`, a `LIMIT` and an `OFFSET` written as three consecutive operators
/// with another after them. The queries ahead of this one resolve first:
/// `MATCH (a:Nope) ORDER BY a.id LIMIT 1 OFFSET 1 RETURN ...` gives this error, the same after
/// `RETURN ... NEXT` the label's (bigquerytest-503519, dry runs, 2026-12-08).
fn reject_order_by_limit_offset(ops: &[ast::GqlOperator]) -> Result<()> {
    let clauses = |op: &ast::GqlOperator| {
        let ast::GqlOperator::OrderByAndPage(op) = op else {
            return (false, false, false);
        };
        let page = op.page.as_ref();
        (
            op.order_by.is_some(),
            page.is_some_and(|page| page.limit.is_some()),
            page.is_some_and(|page| page.offset.is_some()),
        )
    };
    let order_by_limit_offset = [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ];
    let mut windows = ops[..ops.len() - 1].windows(3);
    match windows.find(|window| window.iter().map(clauses).eq(order_by_limit_offset)) {
        Some(window) => Err(Error::invalid_clause(
            Some(window[2].span()),
            "ORDER BY LIMIT OFFSET is not allowed; please use ORDER BY OFFSET LIMIT",
        )),
        None => Ok(()),
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_graph_operator_block(
        &mut self,
        property_graph: Arc<dyn PropertyGraph>,
        ops: &ast::GqlOperatorList,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let input = WorkingTable::single_row(ops.span);
        let resolved = self.resolve_graph_operator_list(property_graph.as_ref(), ops, input)?;
        let column_list = resolved.scan.column_list().to_vec();
        let scan = r::Scan::GraphTable(r::GraphTableScan {
            property_graph,
            input_scan: Box::new(resolved.scan),
            shape_expr_list: Vec::new(),
            column_list,
        });
        Ok((scan, resolved.names))
    }

    pub(super) fn resolve_graph_operator_list(
        &mut self,
        property_graph: &dyn PropertyGraph,
        ops: &ast::GqlOperatorList,
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        check_operator_order(&ops.ops)?;

        let mut scan_list = Vec::with_capacity(ops.ops.len());
        for op in &ops.ops {
            let resolved = self.resolve_graph_operator(property_graph, op, input)?;

            let next_input = r::Scan::GraphRef(r::GraphRefScan {
                column_list: columns_of(&resolved.names),
            });
            scan_list.push(resolved.scan);
            input = WorkingTable {
                scan: next_input,
                ..resolved
            };
        }

        let column_list = scan_list
            .last()
            .expect("the list was checked non-empty")
            .column_list()
            .to_vec();
        Ok(WorkingTable {
            scan: r::Scan::GraphLinear(r::GraphLinearScan {
                scan_list,
                column_list,
            }),
            ..input
        })
    }

    fn resolve_graph_operator(
        &mut self,
        property_graph: &dyn PropertyGraph,
        op: &ast::GqlOperator,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        match op {
            ast::GqlOperator::List(nested) => {
                self.resolve_graph_operator_list(property_graph, nested, input)
            }
            ast::GqlOperator::Return(return_op) => self.resolve_graph_select(
                SelectKind::GraphReturn,
                &return_op.select,
                return_op.order_by_and_page.as_ref(),
                return_op.span,
                input,
            ),
            ast::GqlOperator::Match(match_op) => {
                self.resolve_graph_match(property_graph, match_op, input)
            }
            ast::GqlOperator::Let(let_op) => self.resolve_graph_let(let_op, input),
            ast::GqlOperator::Filter(filter) => self.resolve_graph_filter(filter, input),
            ast::GqlOperator::OrderByAndPage(order_page) => {
                self.resolve_graph_order_page(order_page, input)
            }
            ast::GqlOperator::With(with_op) => self.resolve_graph_select(
                SelectKind::GraphWith,
                &with_op.select,
                None,
                with_op.span,
                input,
            ),
            ast::GqlOperator::For(for_op) => self.resolve_graph_for(for_op, input),
            ast::GqlOperator::Sample(sample) => self.resolve_graph_sample(sample, input),
            ast::GqlOperator::InlineSubqueryCall(call) => {
                self.resolve_graph_inline_call(call, input)
            }
            ast::GqlOperator::NamedCall(call) => self.resolve_graph_named_call(call, input),
            ast::GqlOperator::SetOperation(set_op) => {
                self.resolve_graph_set_operation(property_graph, set_op, input)
            }
            // One arm keeps this recursive frame to a single error temporary at opt-level 0.
            ast::GqlOperator::Insert(_)
            | ast::GqlOperator::Set(_)
            | ast::GqlOperator::Remove(_)
            | ast::GqlOperator::Delete(_) => Err(unsupported_graph_dml(op)),
        }
    }

    /// Resolves the select list of a RETURN or WITH operator and what follows it.
    fn resolve_graph_select(
        &mut self,
        kind: SelectKind,
        select: &ast::Select,
        suffix: Option<&ast::GqlOrderByAndPage>,
        span: crate::Span,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        if let Some(span) = advanced_grouping_span(select) {
            let operator = match kind {
                SelectKind::GraphWith => "WITH",
                _ => "RETURN",
            };
            return Err(Error::invalid_clause(
                Some(span),
                format!("{operator} does not support ROLLUP, CUBE, or GROUPING SETS"),
            ));
        }
        if select.hint.is_some() {
            return Err(Error::unsupported(
                "a hint on a GQL RETURN (GoogleSQL accepts the syntax but resolves nothing from \
                 it, so no resolved node carries it, and bigquerysql does not drop a hint \
                 silently)",
            ));
        }
        let scope = self.graph_scope(&input.names);
        let order_by = suffix.and_then(|suffix| suffix.order_by.as_ref());
        let input = SelectInput {
            kind,
            scan: input.scan,
            scope: &scope,
            kept_columns: Vec::new(),
            query_alias: GRAPH_TABLE_PRODUCER,
            force_output_columns: true,
            privacy: None,
        };
        let (scan, names) =
            self.in_own_select_projects(|a| a.resolve_select_over(select, order_by, input))?;
        self.reject_graph_output_capture_collisions(&names, span)?;
        let mut resolved = WorkingTable {
            scan,
            names,
            names_span: span,
        };
        if let Some(page) = suffix.and_then(|suffix| suffix.page.as_ref()) {
            resolved = self.resolve_graph_page(page, resolved)?;
        }
        check_unambiguous(&resolved.names, select.select_list_span)?;
        Ok(resolved)
    }

    fn resolve_graph_match(
        &mut self,
        property_graph: &dyn PropertyGraph,
        match_op: &ast::GqlMatch,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let hint_list = self.resolve_hint(match_op.hint.as_deref())?;
        let (mut pattern, names) =
            self.resolve_graph_pattern(property_graph, &match_op.pattern, &input.names)?;
        pattern.hint_list = hint_list;
        let names = if match_op.optional {
            restore_multiply_declared_names(input.names, names)
        } else {
            names
        };
        let input_columns = input.scan.column_list().iter().cloned();
        pattern.column_list.splice(0..0, input_columns);
        pattern.input_scan = Some(Box::new(input.scan));
        pattern.optional = match_op.optional;

        Ok(WorkingTable {
            scan: r::Scan::GraphPattern(pattern),
            names,
            names_span: match_op.pattern.span,
        })
    }

    fn resolve_graph_let(
        &mut self,
        let_op: &ast::GqlLet,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let mut names = input.names;
        let mut column_list = input.scan.column_list().to_vec();
        let mut exprs = Vec::with_capacity(let_op.defs.len());

        for definition in &let_op.defs {
            let resolved =
                self.resolve_graph_operator_expr(&definition.value, &scope, "GQL LET")?;
            self.reject_graph_capture_redeclaration(&definition.name.name, definition.name.span)?;
            let name: Arc<str> = definition.name.name.as_str().into();
            let column =
                self.new_column_for_expr(GRAPH_TABLE_PRODUCER, Arc::clone(&name), &resolved);
            column_list.push(column.clone());
            exprs.push(r::ComputedColumn {
                column: column.clone(),
                expr: resolved,
            });
            names.push(NamedColumn::explicit(name, column));
        }
        check_unambiguous(&names, let_op.defs_span)?;

        Ok(WorkingTable {
            scan: project_scan(input.scan, exprs, column_list),
            names,
            names_span: let_op.span,
        })
    }

    fn resolve_graph_filter(
        &mut self,
        filter: &ast::GqlFilter,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let scope = self.graph_scope(&input.names);
        let predicate =
            self.resolve_graph_operator_expr(&filter.where_clause.expr, &scope, "GQL FILTER")?;
        let predicate =
            self.coerce_to_bool(predicate, "WHERE clause", filter.where_clause.expr.span())?;
        Ok(WorkingTable {
            scan: wrap_in_filter(input.scan, predicate),
            ..input
        })
    }

    pub(super) fn graph_scope(&self, names: &[NamedColumn]) -> Scope {
        let mut scope = Scope {
            columns: Rc::new(NameList::new(names.to_vec())),
            ..Scope::default()
        };
        if names.iter().any(|named| named.is_value_table_column) {
            scope.range_vars = Rc::new(
                names
                    .iter()
                    .filter(|named| named.is_value_table_column && !is_internal_alias(&named.name))
                    .map(|named| RangeVariable {
                        name: named.name.to_string(),
                        columns: Rc::new(NameList::new(vec![named.clone()])),
                        pseudo_columns: no_columns(),
                        value_table: true,
                        pattern_variable: false,
                    })
                    .collect(),
            );
        }
        scope.correlated_by(self.correlation.clone())
    }

    fn resolve_graph_operator_expr(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        clause: &'static str,
    ) -> Result<r::Expr> {
        let context = ExprContext {
            horizontal_aggregation: HorizontalAggregationContext::Allowed,
            analytic: AnalyticContext::Allowed,
            ..ExprContext::clause(clause)
        };
        self.in_graph_context(context, |analyzer| analyzer.resolve_expr(expr, scope))
    }

    pub(in crate::analyzer::graph) fn in_graph_context<T>(
        &mut self,
        context: ExprContext,
        resolve: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let position = context.clause;
        let saved_analytic = std::mem::take(&mut self.analytic);
        let resolved = self.in_context(context, resolve);
        let has_analytic = self.has_analytic();
        self.analytic = saved_analytic;
        let resolved = resolved?;
        if has_analytic {
            return Err(Error::unsupported(format!(
                "analytic expression resolution in {position}"
            )));
        }
        Ok(resolved)
    }
}

pub(super) fn check_unambiguous(names: &[NamedColumn], span: crate::Span) -> Result<()> {
    let mut seen = NameSet::default();
    match names.iter().find(|named| !seen.insert(&named.name)) {
        Some(named) => Err(ambiguous_name(span, &named.name)),
        None => Ok(()),
    }
}

fn advanced_grouping_span(select: &ast::Select) -> Option<crate::Span> {
    let group_by = select.group_by.as_ref()?;
    let ast::GroupByKind::Items(items) = &group_by.kind else {
        return None;
    };
    items
        .iter()
        .any(|item| {
            matches!(
                item.kind,
                ast::GroupingItemKind::RollupOrCube(_) | ast::GroupingItemKind::GroupingSets(_)
            )
        })
        .then_some(group_by.span)
}

fn restore_multiply_declared_names(
    mut working_names: Vec<NamedColumn>,
    merged_names: Vec<NamedColumn>,
) -> Vec<NamedColumn> {
    let added: Vec<NamedColumn> = merged_names
        .into_iter()
        .filter(|named| {
            !working_names
                .iter()
                .any(|working| working.name.eq_ignore_case(&named.name))
        })
        .collect();
    working_names.extend(added);
    working_names
}
