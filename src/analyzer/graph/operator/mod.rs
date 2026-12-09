use crate::ascii::EqIgnoreCase as _;
use std::rc::Rc;
use std::sync::Arc;

use crate::ascii::NameSet;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;

use super::super::{Analyzer, NameList, NamedColumn, Scope, scope::RangeVariable, wrap_in_filter};

mod extended;

use super::{GRAPH_TABLE_PRODUCER, ambiguous_name};

pub(super) struct WorkingTable {
    pub(super) scan: r::Scan,
    pub(super) names: Vec<NamedColumn>,
    pub(super) names_span: crate::Span,
}

/// A graph RETURN or WITH operator; WITH projects like a RETURN without ORDER BY or paging.
#[derive(Clone, Copy)]
pub(super) enum GraphProjection<'a> {
    Return(&'a ast::GqlReturn),
    With(&'a ast::GqlWith),
}

impl<'a> GraphProjection<'a> {
    fn select(self) -> &'a ast::Select {
        match self {
            Self::Return(return_op) => &return_op.select,
            Self::With(with_op) => &with_op.select,
        }
    }

    fn order_by_and_page(self) -> Option<&'a ast::GqlOrderByAndPage> {
        match self {
            Self::Return(return_op) => return_op.order_by_and_page.as_ref(),
            Self::With(_) => None,
        }
    }

    fn span(self) -> crate::Span {
        match self {
            Self::Return(return_op) => return_op.span,
            Self::With(with_op) => with_op.span,
        }
    }

    fn clause(self) -> &'static str {
        match self {
            Self::Return(_) => "Graph RETURN operator",
            Self::With(_) => "Graph WITH operator",
        }
    }

    fn distinct_clause(self) -> &'static str {
        match self {
            Self::Return(_) => "RETURN DISTINCT",
            Self::With(_) => "WITH DISTINCT",
        }
    }

    fn distinct_producer(self) -> &'static str {
        match self {
            Self::Return(_) => GRAPH_TABLE_PRODUCER,
            Self::With(_) => "$distinct",
        }
    }
}

/// The name of a graph DML operator; BigQuery rejects them all.
fn graph_dml_name(op: &ast::GqlOperator) -> Option<&'static str> {
    match op {
        ast::GqlOperator::Insert(_) => Some("INSERT"),
        ast::GqlOperator::Set(_) => Some("SET"),
        ast::GqlOperator::Remove(_) => Some("REMOVE"),
        ast::GqlOperator::Delete(_) => Some("DELETE"),
        ast::GqlOperator::List(_)
        | ast::GqlOperator::Match(_)
        | ast::GqlOperator::Return(_)
        | ast::GqlOperator::Let(_)
        | ast::GqlOperator::Filter(_)
        | ast::GqlOperator::OrderByAndPage(_)
        | ast::GqlOperator::With(_)
        | ast::GqlOperator::For(_)
        | ast::GqlOperator::Sample(_)
        | ast::GqlOperator::NamedCall(_)
        | ast::GqlOperator::InlineSubqueryCall(_)
        | ast::GqlOperator::SetOperation(_) => None,
    }
}

/// The name of a graph `SET`, `REMOVE` or `DELETE`, which nothing may follow in its linear query.
fn terminal_update_name(op: &ast::GqlOperator) -> Option<&'static str> {
    graph_dml_name(op).filter(|_| !matches!(op, ast::GqlOperator::Insert(_)))
}

/// BigQuery rejects an operator that follows a `SET`, `REMOVE` or `DELETE` before it resolves
/// any operator of that linear query; the grammar lets only `RETURN` follow one.
fn reject_an_operator_after_a_terminal_update(ops: &ast::GqlOperatorList) -> Result<()> {
    for pair in ops.ops.windows(2) {
        let [update, next] = pair else {
            unreachable!("windows(2) yields pairs")
        };
        let Some(name) = terminal_update_name(update) else {
            continue;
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

/// The rejections a linear query owes before any of its operators resolves. One call keeps the
/// recursive operator-list frame to a single error temporary at opt-level 0.
fn reject_misordered_operators(ops: &ast::GqlOperatorList) -> Result<()> {
    if ops.ops.is_empty() {
        return Err(Error::unsupported("empty GQL operator list"));
    }
    reject_an_operator_after_a_terminal_update(ops)?;
    reject_order_by_limit_offset(&ops.ops)
}

/// BigQuery's graph DML operators are all off; each is rejected in its turn, after the
/// operators before it resolve.
fn reject_graph_dml(op: &ast::GqlOperator) -> Error {
    let name = graph_dml_name(op).expect("only a graph DML operator is rejected as one");
    Error::analysis_of(
        AnalysisKind::FeatureNotEnabled,
        Some(op.span()),
        format!("Graph {name} is not supported"),
    )
}

fn finish_graph_operator_block(
    property_graph: Arc<dyn PropertyGraph>,
    resolved: WorkingTable,
) -> (r::Scan, Vec<NamedColumn>) {
    let column_list = resolved.scan.column_list().to_vec();
    (
        r::Scan::GraphTable(r::GraphTableScan {
            property_graph,
            input_scan: Box::new(resolved.scan),
            shape_expr_list: Vec::new(),
            column_list,
        }),
        resolved.names,
    )
}

impl Analyzer<'_> {
    pub(super) fn resolve_graph_operator_block(
        &mut self,
        property_graph: Arc<dyn PropertyGraph>,
        ops: &ast::GqlOperatorList,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let resolved = self.resolve_graph_operator_list(
            property_graph.as_ref(),
            ops,
            WorkingTable {
                scan: r::Scan::SingleRow,
                names: Vec::new(),
                names_span: ops.span,
            },
        )?;
        Ok(finish_graph_operator_block(property_graph, resolved))
    }

    pub(super) fn resolve_graph_operator_list(
        &mut self,
        property_graph: &dyn PropertyGraph,
        ops: &ast::GqlOperatorList,
        mut input: WorkingTable,
    ) -> Result<WorkingTable> {
        reject_misordered_operators(ops)?;

        let mut scan_list = Vec::with_capacity(ops.ops.len());
        for op in &ops.ops {
            let resolved = self.resolve_graph_operator(property_graph, op, input)?;

            let next_columns = resolved
                .names
                .iter()
                .map(|named| named.column.clone())
                .collect();
            scan_list.push(resolved.scan);
            input = WorkingTable {
                scan: r::Scan::GraphRef(r::GraphRefScan {
                    column_list: next_columns,
                }),
                names: resolved.names,
                names_span: resolved.names_span,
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
            names: input.names,
            names_span: input.names_span,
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
            ast::GqlOperator::Return(return_op) => {
                self.resolve_graph_return(GraphProjection::Return(return_op), input)
            }
            ast::GqlOperator::Match(match_op) => {
                self.resolve_graph_match(property_graph, match_op, input)
            }
            ast::GqlOperator::Let(let_op) => self.resolve_graph_let(let_op, input),
            ast::GqlOperator::Filter(filter) => self.resolve_graph_filter(filter, input),
            ast::GqlOperator::OrderByAndPage(order_page) => {
                self.resolve_graph_order_page(order_page, input)
            }
            ast::GqlOperator::With(with_op) => self.resolve_graph_with(with_op, input),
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
            | ast::GqlOperator::Delete(_) => Err(reject_graph_dml(op)),
        }
    }

    fn resolve_graph_return(
        &mut self,
        projection: GraphProjection<'_>,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        self.in_own_select_projects(|analyzer| {
            analyzer.resolve_graph_return_own_projects(projection, input)
        })
    }

    fn resolve_graph_return_own_projects(
        &mut self,
        projection: GraphProjection<'_>,
        input: WorkingTable,
    ) -> Result<WorkingTable> {
        let clause = projection.clause();
        let select = projection.select();
        if select.hint.is_some() {
            return Err(Error::unsupported(
                "a hint on a GQL RETURN (GoogleSQL accepts the syntax but resolves nothing from \
                 it, so no resolved node carries it, and bigquerysql does not drop a hint \
                 silently)",
            ));
        }
        if select.with_modifier.is_some()
            || select.select_as.is_some()
            || select.from.is_some()
            || select.where_clause.is_some()
            || select.having.is_some()
            || select.qualify.is_some()
            || select.window_clause.is_some()
        {
            return Err(Error::unsupported(
                "non-RETURN SELECT clause in a GQL RETURN operator",
            ));
        }
        if let Some(span) = advanced_grouping_span(select) {
            return Err(Error::invalid_clause(
                Some(span),
                "RETURN does not support ROLLUP, CUBE, or GROUPING SETS",
            ));
        }
        let scope = self.graph_scope(&input.names);
        self.begin_aggregation(
            &scope,
            None,
            Vec::new(),
            match projection {
                GraphProjection::Return(_) => {
                    crate::analyzer::aggregate::AggregationOutput::GraphReturn
                }
                GraphProjection::With(_) => {
                    crate::analyzer::aggregate::AggregationOutput::GraphWith
                }
            },
        );
        self.begin_analytic();
        let order_by = projection
            .order_by_and_page()
            .and_then(|suffix| suffix.order_by.as_ref());
        let resolved_items = self.resolve_select_list(
            select,
            &scope,
            crate::analyzer::SelectForm {
                clause,
                second_pass_clause: clause,
                requires_column_names: true,
                ..crate::analyzer::SelectForm::query(true)
            },
            crate::analyzer::select::SelectListContext {
                query_alias: GRAPH_TABLE_PRODUCER,
                has_tail: order_by.is_some(),
                force_output_columns: true,
            },
        )?;

        self.finish_graph_return(projection, input.scan, &scope, resolved_items)
    }

    fn finish_graph_return(
        &mut self,
        projection: GraphProjection<'_>,
        input: r::Scan,
        scope: &Scope,
        resolved_items: Vec<super::super::select::SelectOutput>,
    ) -> Result<WorkingTable> {
        let select = projection.select();
        let order_by = projection
            .order_by_and_page()
            .and_then(|suffix| suffix.order_by.as_ref());
        let (scan, names) = self.add_remaining_scans_for_select(
            input,
            resolved_items,
            Vec::new(),
            false,
            super::super::select::SelectTail {
                distinct: select
                    .distinct
                    .then_some(super::super::select::SelectDistinct::Graph {
                        clause: projection.distinct_clause(),
                        producer: projection.distinct_producer(),
                    }),
                order_by,
                ordinals: crate::analyzer::OrderByOrdinals::RejectedInGql,
                ..super::super::select::SelectTail::default()
            },
            scope,
        )?;
        let mut resolved = WorkingTable {
            scan,
            names,
            names_span: projection.span(),
        };
        self.reject_graph_output_capture_collisions(&resolved.names, projection.span())?;
        if let Some(suffix) = projection.order_by_and_page()
            && let Some(page) = &suffix.page
        {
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
        let (mut scan, names) =
            self.resolve_graph_pattern(property_graph, &match_op.pattern, &input.names)?;
        let r::Scan::GraphPattern(pattern) = &mut scan else {
            unreachable!("resolve_graph_pattern returns a GraphPatternScan")
        };
        pattern.hint_list = hint_list;
        let names = if match_op.optional {
            restore_multiply_declared_names(input.names, names)
        } else {
            names
        };
        let mut column_list = input.scan.column_list().to_vec();
        column_list.extend(pattern.column_list.iter().cloned());
        pattern.column_list = column_list;
        pattern.input_scan = Some(Box::new(input.scan));
        pattern.optional = match_op.optional;

        Ok(WorkingTable {
            scan,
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
            let resolved = self.resolve_graph_scalar_expr(&definition.value, &scope, "GQL LET")?;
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
            scan: crate::analyzer::project_scan(input.scan, exprs, column_list),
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
            self.resolve_graph_scalar_expr(&filter.where_clause.expr, &scope, "GQL FILTER")?;
        let predicate =
            self.coerce_to_bool(predicate, "WHERE clause", filter.where_clause.expr.span())?;
        Ok(WorkingTable {
            scan: wrap_in_filter(input.scan, predicate),
            names: input.names,
            names_span: input.names_span,
        })
    }

    pub(super) fn graph_scope(&self, names: &[NamedColumn]) -> Scope {
        let mut scope = Scope {
            columns: Rc::new(NameList::new(names.to_vec())),
            ..Scope::empty()
        };
        if names.iter().any(|named| named.is_value_table_column) {
            scope.range_vars = Rc::new(
                names
                    .iter()
                    .filter(|named| {
                        named.is_value_table_column
                            && !super::super::scope::is_internal_alias(&named.name)
                    })
                    .map(|named| RangeVariable {
                        name: named.name.to_string(),
                        columns: Rc::new(NameList::new(vec![named.clone()])),
                        pseudo_columns: super::super::scope::no_columns(),
                        value_table: true,
                        pattern_variable: false,
                    })
                    .collect(),
            );
        }
        scope.correlated_by(self.correlation.clone())
    }

    pub(in crate::analyzer::graph) fn resolve_graph_scalar_expr(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        position: &'static str,
    ) -> Result<r::Expr> {
        let allows_analytic = matches!(position, "GQL LET" | "GQL FILTER");
        let context = crate::analyzer::ExprContext {
            clause: position,
            horizontal_aggregation: crate::analyzer::HorizontalAggregationContext::Allowed,
            analytic: if allows_analytic {
                crate::analyzer::AnalyticContext::Allowed
            } else {
                crate::analyzer::AnalyticContext::Forbidden
            },
            ..crate::analyzer::ExprContext::default()
        };
        self.in_graph_context(context, |analyzer| analyzer.resolve_expr(expr, scope))
    }

    pub(in crate::analyzer::graph) fn in_graph_context<T>(
        &mut self,
        context: crate::analyzer::ExprContext,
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

pub(super) fn advanced_grouping_span(select: &ast::Select) -> Option<crate::Span> {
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

/// Rejects an `ORDER BY`, a `LIMIT` and an `OFFSET` written as three consecutive operators of
/// one linear query. BigQuery checks this before resolving any of the query's operators, but
/// after the queries ahead of it: `MATCH (a:Nope) ORDER BY a.id LIMIT 1 OFFSET 1 RETURN ...`
/// answers this rejection, the same after `RETURN ... NEXT` answers the label first
/// (bigquerytest-503519, dry runs, 2026-12-08).
fn reject_order_by_limit_offset(ops: &[ast::GqlOperator]) -> Result<()> {
    let Some(ahead_of_the_last) = ops.len().checked_sub(1) else {
        return Ok(());
    };
    for window in ops[..ahead_of_the_last].windows(3) {
        let [
            ast::GqlOperator::OrderByAndPage(order),
            ast::GqlOperator::OrderByAndPage(limit),
            ast::GqlOperator::OrderByAndPage(offset),
        ] = window
        else {
            continue;
        };
        let only_order_by = order.order_by.is_some() && order.page.is_none();
        let only = |op: &ast::GqlOrderByAndPage, limit: bool| {
            op.order_by.is_none()
                && op.page.as_ref().is_some_and(|page| {
                    page.limit.is_some() == limit && page.offset.is_some() != limit
                })
        };
        if only_order_by && only(limit, true) && only(offset, false) {
            return Err(Error::invalid_clause(
                Some(offset.span),
                "ORDER BY LIMIT OFFSET is not allowed; please use ORDER BY OFFSET LIMIT",
            ));
        }
    }
    Ok(())
}
