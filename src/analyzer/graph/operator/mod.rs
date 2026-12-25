use std::rc::Rc;
use std::sync::Arc;

use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;

use super::super::{
    AnalyticContext, Analyzer, ExprContext, HorizontalAggregationContext, NamedColumn, Scope,
    SelectInput, SelectKind, SharedNames, columns_of,
    index::Names,
    no_columns, project_scan,
    scope::{RangeVariable, is_internal_alias},
    select::hinted_scan,
    shared_names, wrap_in_filter,
};

mod extended;

use super::{GRAPH_TABLE_PRODUCER, ambiguous_name};

#[derive(Clone)]
pub(crate) struct WorkingTable {
    pub(super) scan: r::Scan,
    pub(super) names: SharedNames,
    pub(super) names_span: crate::Span,
}

impl WorkingTable {
    pub(super) fn single_row(span: crate::Span) -> Self {
        WorkingTable {
            scan: r::Scan::SingleRow,
            names: no_columns(),
            names_span: span,
        }
    }
}

/// Checks the order of a linear query's operators, which BigQuery does before resolving any of
/// them. One call keeps the recursive operator-list frame to a single error temporary at
/// opt-level 0.
fn check_operator_order(ops: &[ast::GqlOperator]) -> Result<()> {
    reject_operator_after_update(ops)?;
    reject_order_by_limit_offset(ops)
}

/// Nothing may follow a `SET`, `REMOVE` or `DELETE`; the grammar lets only `RETURN` do so.
fn reject_operator_after_update(ops: &[ast::GqlOperator]) -> Result<()> {
    for (update, next) in ops.iter().zip(&ops[1..]) {
        let verb = match update {
            ast::GqlOperator::Dml(update) if update.verb != "INSERT" => update.verb,
            _ => continue,
        };
        let message = match next {
            ast::GqlOperator::Return(_) => {
                format!("RETURN after {verb} is not supported in a linear query")
            }
            _ => format!("{verb} cannot be followed by other operators in a linear query"),
        };
        reject!(next.span(), "{message}");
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
        Some(window) => Err(invalid!(
            window[2].span(),
            "ORDER BY LIMIT OFFSET is not allowed; please use ORDER BY OFFSET LIMIT"
        )),
        None => Ok(()),
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_graph_operator_list(
        &mut self,
        ops: &ast::GqlOperatorList,
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        check_operator_order(ops)?;

        let mut scan_list = Vec::with_capacity(ops.len());
        for op in ops {
            let resolved = self.resolve_graph_operator(op, input)?;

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
            .expect("the grammar has no empty operator list")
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
        op: &ast::GqlOperator,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        match op {
            ast::GqlOperator::List(nested) => self.resolve_graph_operator_list(nested, input),
            ast::GqlOperator::Return(return_op) => self.resolve_graph_select(
                SelectKind::GraphReturn,
                &return_op.select,
                return_op.order_by_and_page.as_ref(),
                return_op.span,
                input,
            ),
            ast::GqlOperator::Match(match_op) => self.resolve_graph_match(match_op, input),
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
                self.resolve_graph_set_operation(set_op, input)
            }
            // An error in its turn, after the operators before it resolve.
            ast::GqlOperator::Dml(dml) => {
                Err(invalid!(dml.span, "Graph {} is not supported", dml.verb))
            }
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
            reject!(
                span,
                "{operator} does not support ROLLUP, CUBE, or GROUPING SETS"
            );
        }
        let hints = self.resolve_hint(select.hint.as_ref())?;
        let scope = self.graph_scope(&input.names);
        let order_by = suffix.and_then(|suffix| suffix.order_by.as_ref());
        let input = SelectInput {
            kind,
            scan: input.scan,
            scope: &scope,
            query_alias: GRAPH_TABLE_PRODUCER,
            force_output_columns: true,
            privacy: None,
        };
        let (scan, names) = self.resolve_select_over(select, order_by, input)?;
        self.reject_graph_output_capture_collisions(&names, span)?;
        let mut resolved = WorkingTable {
            scan: hinted_scan(scan, hints),
            names,
            names_span: span,
        };
        if let Some(page) = suffix.and_then(|suffix| suffix.page.as_ref()) {
            resolved = self.resolve_graph_page(page, resolved)?;
        }
        check_unambiguous(&resolved.names, select.select_list.span)?;
        Ok(resolved)
    }

    fn resolve_graph_match(
        &mut self,
        match_op: &ast::GqlMatch,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let hint_list = self.resolve_hint(match_op.hint.as_deref())?;
        let (mut pattern, names) = self.resolve_graph_pattern(&match_op.pattern, &input.names)?;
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
        let context = operator_context("LET");
        let (scan, exprs) = self.resolve_over_graph_rows(input.scan, context, |analyzer| {
            let mut exprs = Vec::with_capacity(let_op.defs.len());
            for definition in &let_op.defs {
                let expr = analyzer.resolve_expr(&definition.value, &scope)?;
                let ast::Identifier { name, span } = &definition.name;
                analyzer.reject_graph_capture_redeclaration(name, *span)?;
                let name = Arc::clone(name);
                let column =
                    analyzer.new_column_for_expr(GRAPH_TABLE_PRODUCER, Arc::clone(&name), &expr);
                column_list.push(column.clone());
                Rc::make_mut(&mut names).push(NamedColumn::explicit(name, column.clone()));
                exprs.push(r::ComputedColumn { column, expr });
            }
            Ok(exprs)
        })?;
        check_unambiguous(&names, let_op.defs.span)?;

        Ok(WorkingTable {
            scan: project_scan(scan, exprs, column_list),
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
        let condition = &filter.where_clause.expr;
        let context = operator_context("WHERE clause");
        let (scan, predicate) = self.resolve_over_graph_rows(input.scan, context, |analyzer| {
            let predicate = analyzer.resolve_expr(condition, &scope)?;
            analyzer.coerce_to_bool(predicate, "WHERE clause", condition.span())
        })?;
        Ok(WorkingTable {
            scan: wrap_in_filter(scan, predicate),
            ..input
        })
    }

    /// The scope of an operator over `names`, in which the weight of a sample is a range
    /// variable too.
    pub(super) fn graph_scope(&self, names: &SharedNames) -> Scope {
        let mut scope = self.scope_of(Rc::clone(names));
        let weights = names.value_tables();
        let weights: Vec<_> = weights
            .filter(|weight| !is_internal_alias(&weight.name))
            .map(|weight| RangeVariable {
                name: Arc::clone(&weight.name),
                columns: shared_names([weight.clone()]),
                pseudo_columns: no_columns(),
                value_table: true,
                pattern_variable: false,
            })
            .collect();
        if !weights.is_empty() {
            scope.range_vars = Rc::new(Names::new(weights));
        }
        scope
    }

    /// Resolves the expressions of an operator over the rows of `input`, with which it also
    /// computes the analytic functions in them.
    pub(super) fn resolve_over_graph_rows<T>(
        &mut self,
        input: r::Scan,
        context: ExprContext,
        resolve: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(r::Scan, T)> {
        let outer = std::mem::take(&mut self.block.analytic);
        let resolved = self
            .in_context(context, resolve)
            .and_then(|resolved| Ok((self.finish_analytic(input)?, resolved)));
        self.block.analytic = outer;
        resolved
    }
}

fn operator_context(clause: &'static str) -> ExprContext {
    ExprContext {
        horizontal_aggregation: HorizontalAggregationContext::Allowed,
        analytic: AnalyticContext::Allowed,
        ..ExprContext::from(clause)
    }
}

pub(super) fn check_unambiguous(names: &[NamedColumn], span: crate::Span) -> Result<()> {
    let mut seen = NameSet::default();
    if names.iter().all(|named| seen.insert(&named.name)) {
        return Ok(());
    }
    let repeats = |named: &&NamedColumn| {
        let mut others = names
            .iter()
            .filter(|other| other.name.eq_ignore_case(&named.name));
        others.nth(1).is_some()
    };
    let named = names.iter().find(repeats).expect("a name is seen twice");
    Err(ambiguous_name(span, &named.name))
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
    mut working_names: SharedNames,
    merged_names: SharedNames,
) -> SharedNames {
    let is_new = |named: &&NamedColumn| working_names.first(&named.name).is_none();
    let added: Vec<_> = merged_names.iter().filter(is_new).cloned().collect();
    Rc::make_mut(&mut working_names).extend(added);
    working_names
}
