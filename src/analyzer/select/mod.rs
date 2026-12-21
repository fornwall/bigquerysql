pub(super) mod dot_star;
pub(super) mod select_as;
pub(super) mod star;

use super::expr::name::implicit_field_name;
use super::index::Named;
use super::privacy::{PrivacyOptions, reject_privacy_query_without_grouping};
use super::{
    AnalyticContext, Analyzer, DeferredDotStar, ExprContext, NameList, NamedColumn,
    OrderByOrdinals, Scope, SharedNames, StarDomain, StarReplacements, is_internal_alias, pipe,
    project_scan, types, wrap_in_filter, wrap_in_order_by, wrap_in_project, wrap_in_sorted_project,
};
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, FunctionKind};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::types::Type;
use star::reject_star_without_columns;
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

struct SelectInput {
    scan: r::Scan,
    scope: Scope,
    hints: Vec<r::ResolvedOption>,
    privacy_mode: Option<super::aggregate::PrivacyMode>,
}

#[derive(Default)]
pub(super) struct SelectProjects {
    pub(super) before_aggregation: Vec<r::ComputedColumn>,
    pub(super) after_aggregation: Vec<r::ComputedColumn>,
    pub(super) after_analytic: Vec<r::ComputedColumn>,
    pub(super) column_widths: Vec<usize>,
    pub(super) pipe_aggregate_group_columns: Vec<NamedColumn>,
    pub(super) subqueries: super::expr::subquery::SelectSubqueries,
}

/// Whether an expression aggregates or calls a window function, directly or through a column
/// it reads.
#[derive(Clone, Copy, Default)]
pub(super) struct Findings {
    pub(super) has_aggregation: bool,
    pub(super) has_analytic: bool,
}

impl Findings {
    pub(super) fn any(self) -> bool {
        self.has_aggregation || self.has_analytic
    }
}

pub(super) struct SelectOutput {
    pub(super) named: NamedColumn,
    pub(super) findings: Findings,
    pub(super) computed: Option<r::ComputedColumn>,
    pub(super) source_span: Span,
    distinct_source: Option<r::Expr>,
}

#[derive(Clone, Copy)]
pub(super) struct SelectForm {
    pub(super) clause: &'static str,
    pub(super) second_pass_clause: &'static str,
    pub(super) is_pipe_aggregate: bool,
    pub(super) allows_aggregation: bool,
    pub(super) allows_analytic: bool,
    pub(super) over_an_input_table: bool,
    pub(super) nothing_computed_leaves_the_input_scan: bool,
    pub(super) every_item_must_contain: EveryItemMustContain,
    /// Whether every expression item needs an alias or a path to name it, as in a GQL RETURN or
    /// WITH, where no `$colN` name is invented.
    pub(super) requires_column_names: bool,
}

impl SelectForm {
    pub(super) fn query(has_from: bool) -> Self {
        SelectForm {
            clause: if has_from {
                "SELECT"
            } else {
                "SELECT without FROM clause"
            },
            second_pass_clause: SELECT_LIST_SECOND_PASS_CLAUSE,
            is_pipe_aggregate: false,
            allows_aggregation: has_from,
            allows_analytic: has_from,
            over_an_input_table: has_from,
            nothing_computed_leaves_the_input_scan: false,
            every_item_must_contain: EveryItemMustContain::Anything,
            requires_column_names: false,
        }
    }

    pub(super) fn expr_context(self) -> ExprContext {
        ExprContext {
            clause: self.clause,
            is_pipe_aggregate: self.is_pipe_aggregate,
            allows_aggregation: self.allows_aggregation,
            analytic: if self.allows_analytic {
                AnalyticContext::Allowed
            } else {
                AnalyticContext::Forbidden
            },
            ..ExprContext::default()
        }
    }

    fn select_context(
        self,
        name: &Arc<str>,
        top_level: Option<&ast::Expr>,
        second_pass: bool,
        post_group_by: bool,
    ) -> ExprContext {
        ExprContext {
            clause: if second_pass {
                self.second_pass_clause
            } else {
                self.clause
            },
            post_group_by,
            top_level_alias: Some(Arc::clone(name)),
            top_level_expr: top_level.map(|e| e.unparenthesized().span()),
            ..self.expr_context()
        }
    }

    fn pipe(clause: &'static str) -> Self {
        SelectForm {
            clause,
            second_pass_clause: SELECT_LIST_SECOND_PASS_CLAUSE,
            is_pipe_aggregate: false,
            allows_aggregation: false,
            allows_analytic: true,
            over_an_input_table: true,
            nothing_computed_leaves_the_input_scan: true,
            every_item_must_contain: EveryItemMustContain::Anything,
            requires_column_names: false,
        }
    }

    pub(super) fn pipe_select() -> Self {
        SelectForm {
            nothing_computed_leaves_the_input_scan: false,
            ..SelectForm::pipe("pipe SELECT")
        }
    }

    pub(super) fn pipe_extend() -> Self {
        SelectForm::pipe("pipe EXTEND")
    }

    pub(super) fn pipe_window() -> Self {
        SelectForm {
            every_item_must_contain: EveryItemMustContain::AWindowFunction,
            ..SelectForm::pipe("pipe WINDOW")
        }
    }

    pub(super) fn pipe_aggregate() -> Self {
        SelectForm {
            clause: "pipe AGGREGATE",
            second_pass_clause: "AGGREGATE list",
            is_pipe_aggregate: true,
            allows_aggregation: true,
            allows_analytic: false,
            over_an_input_table: true,
            nothing_computed_leaves_the_input_scan: true,
            every_item_must_contain: EveryItemMustContain::AnAggregate,
            requires_column_names: false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum EveryItemMustContain {
    Anything,
    AnAggregate,
    AWindowFunction,
}

impl EveryItemMustContain {
    pub(super) fn missing_from(self, findings: Findings) -> Option<&'static str> {
        match self {
            EveryItemMustContain::Anything => None,
            EveryItemMustContain::AnAggregate => (!findings.has_aggregation)
                .then_some("Pipe AGGREGATE cannot include non-aggregate expressions"),
            EveryItemMustContain::AWindowFunction => (!findings.has_analytic).then_some(
                "Pipe WINDOW expression must include a window function call (with an OVER clause)",
            ),
        }
    }
}

const SELECT_LIST_SECOND_PASS_CLAUSE: &str = "SELECT list";

/// One column of a select list: an expression, or a column or field a star expands to.
pub(super) struct SelectItem<'a> {
    pub(super) name: Arc<str>,
    pub(super) resolved: r::Expr,
    pub(super) kind: SelectItemKind<'a>,
}

pub(super) enum SelectItemKind<'a> {
    Expr {
        ast: &'a ast::Expr,
        /// For an expression that calls an aggregate with GROUP BY modifiers, which resolves
        /// only after the query's GROUP BY: what it computes, read from its syntax.
        group_by_modifier_findings: Option<Findings>,
        is_dot_star_replacement: bool,
    },
    Star {
        span: crate::Span,
        name_is_written: bool,
        dot_star_source: Option<Rc<DeferredDotStar<'a>>>,
    },
}

impl Named for SelectItem<'_> {
    fn name(&self) -> &str {
        &self.name
    }
}

impl<'a> SelectItem<'a> {
    fn name_is_written(&self) -> bool {
        match &self.kind {
            SelectItemKind::Expr { .. } => true,
            SelectItemKind::Star {
                name_is_written, ..
            } => *name_is_written,
        }
    }

    /// The expression the item was written as; `None` for a star's expansion.
    fn ast(&self) -> Option<&'a ast::Expr> {
        match self.kind {
            SelectItemKind::Expr { ast, .. } => Some(ast),
            SelectItemKind::Star { .. } => None,
        }
    }

    pub(super) fn calls_group_by_modifiers(&self) -> bool {
        matches!(
            self.kind,
            SelectItemKind::Expr {
                group_by_modifier_findings: Some(_),
                ..
            }
        )
    }

    pub(super) fn span(&self) -> crate::Span {
        match &self.kind {
            SelectItemKind::Expr { ast, .. } => ast.span(),
            SelectItemKind::Star { span, .. } => *span,
        }
    }

    fn expression_span(&self) -> crate::Span {
        match &self.kind {
            SelectItemKind::Expr { ast, .. } => ast.unparenthesized().span(),
            SelectItemKind::Star { span, .. } => *span,
        }
    }
}

/// What an expression that calls an aggregate with GROUP BY modifiers computes, read from its
/// syntax; `None` when it calls none.
pub(super) fn group_by_modifier_findings(expr: &ast::Expr, src: &str) -> Option<Findings> {
    if !expr
        .span()
        .text(src)
        .as_bytes()
        .windows(b"group".len())
        .any(|window| window.eq_ignore_ascii_case(b"group"))
    {
        return None;
    }
    let mut contains_group_by_modifiers = false;
    let mut has_outer_analytic = false;
    let mut descendants = expr.descendants();
    while let Some(node) = descendants.next() {
        match node {
            Node::Query(_) => descendants.skip_children(),
            Node::Expr(ast::Expr::FunctionCall { modifiers, .. }) => {
                contains_group_by_modifiers |= modifiers
                    .as_deref()
                    .is_some_and(|modifiers| modifiers.group_by.is_some());
            }
            Node::Expr(ast::Expr::AnalyticFunctionCall { .. }) => {
                has_outer_analytic = true;
            }
            _ => {}
        }
    }
    contains_group_by_modifiers.then_some(Findings {
        has_aggregation: true,
        has_analytic: has_outer_analytic,
    })
}

/// Whether the SELECT list may resolve twice: an aggregating list resolves again after grouping,
/// and a list with analytic calls resolves again for its analytic scan.
fn select_may_resolve_twice(select: &ast::Select, form: SelectForm) -> bool {
    if !form.allows_aggregation && !form.allows_analytic {
        return false;
    }
    if form.allows_aggregation && select.group_by.is_some() {
        return true;
    }
    if select.qualify.is_none()
        && select.select_list.iter().all(|column| {
            matches!(
                column,
                ast::SelectColumn::Star { .. }
                    | ast::SelectColumn::Expr {
                        expr: ast::Expr::Path(_),
                        ..
                    }
            )
        })
    {
        return false;
    }
    select.descendants().any(|node| match node {
        Node::Expr(ast::Expr::FunctionCall { name, .. }) if form.allows_aggregation => {
            let [name] = name.names.as_slice() else {
                return true;
            };
            BuiltinFunction::lookup_by_name_or_alias(&name.name)
                .is_none_or(|function| function.kind() == FunctionKind::Aggregate)
        }
        Node::Expr(ast::Expr::AnalyticFunctionCall { .. }) => form.allows_analytic,
        _ => false,
    })
}

const DISTINCT_PRODUCER: &str = "$distinct";

#[derive(Clone, Copy)]
pub(super) enum DistinctSite<'a> {
    SelectList {
        kept_input_column_count: usize,
        item_spans: &'a [Span],
        clause: &'static str,
    },
    PipeOperator(Span),
}

/// The query a select list resolves in.
#[derive(Clone, Copy)]
pub(super) struct SelectListContext<'a> {
    /// The producer of the columns the list computes.
    pub(super) query_alias: &'a str,
    /// Whether HAVING, QUALIFY or ORDER BY follow the list and read its items again.
    pub(super) has_tail: bool,
    /// Whether every item computes a column, even one that passes an input column through.
    pub(super) force_output_columns: bool,
}

/// The clauses resolved over a select list's output, in scan order.
#[derive(Clone, Copy, Default)]
pub(super) struct SelectTail<'a> {
    pub(super) distinct: Option<SelectDistinct>,
    pub(super) having: Option<&'a ast::Having>,
    pub(super) qualify: Option<&'a ast::Qualify>,
    pub(super) order_by: Option<&'a ast::OrderBy>,
    pub(super) ordinals: OrderByOrdinals,
}

#[derive(Clone, Copy)]
pub(super) enum SelectDistinct {
    Sql,
    Graph {
        clause: &'static str,
        producer: &'static str,
    },
}

impl DistinctSite<'_> {
    fn rejection(self, index: usize, column: &NamedColumn, description: &str) -> Error {
        let name: Cow<'_, str> = if is_internal_alias(&column.name) {
            Cow::Owned((index + 1).to_string())
        } else {
            Cow::Borrowed(&column.name)
        };
        let (at, clause) = match self {
            DistinctSite::SelectList {
                kept_input_column_count,
                item_spans,
                clause,
            } => (
                index
                    .checked_sub(kept_input_column_count)
                    .and_then(|item| item_spans.get(item).copied()),
                Cow::Owned(format!("cannot be used in {clause}")),
            ),
            DistinctSite::PipeOperator(at) => {
                (Some(at), Cow::Borrowed("is not supported in pipe DISTINCT"))
            }
        };
        Error::type_mismatch(at, format!("Column {name} of type {description} {clause}"))
    }
}

fn reject_no_from_clauses(select: &ast::Select, order_by: Option<&ast::OrderBy>) -> Result<()> {
    let ast::Select {
        hint: _,
        distinct,
        with_modifier: _,
        select_as: _,
        select_list: _,
        select_list_span: _,
        from: _,
        where_clause,
        group_by,
        having,
        qualify,
        window_clause,
        span: _,
    } = select;
    if let Some(where_clause) = where_clause {
        return Err(Error::invalid_clause(
            Some(where_clause.span),
            "Query without FROM clause cannot have a WHERE clause",
        ));
    }
    if *distinct {
        return Err(Error::invalid_clause(
            Some(select.span),
            "Query without FROM clause cannot use SELECT DISTINCT",
        ));
    }
    for (span, what) in [
        (group_by.as_ref().map(|gb| gb.span), "a GROUP BY"),
        (having.as_ref().map(|h| h.span), "a HAVING"),
        (window_clause.as_ref().map(|w| w.span), "a WINDOW"),
        (order_by.map(|ob| ob.span), "an ORDER BY"),
        (qualify.as_ref().map(|q| q.span), "a QUALIFY"),
    ] {
        if let Some(span) = span {
            return Err(Error::invalid_clause(
                Some(span),
                format!("Query without FROM clause cannot have {what} clause"),
            ));
        }
    }
    Ok(())
}

pub(super) fn output_name(
    alias: Option<&ast::Identifier>,
    expr: &ast::Expr,
    index: usize,
) -> Arc<str> {
    alias
        .map(|a| a.name.as_str())
        .or_else(|| implicit_field_name(expr))
        .map_or_else(|| format!("$col{}", index + 1).into(), Arc::from)
}

/// Whether a GQL output column without an alias takes its name from its expression: only a
/// path does, unlike in SQL, where a field access names its column too.
pub(super) fn names_itself(expr: &ast::Expr) -> bool {
    matches!(expr.unparenthesized(), ast::Expr::Path(_))
}

pub(super) fn unnamed_column(span: Span) -> Error {
    Error::name_not_found(
        Some(span),
        "A name must be explicitly defined for this column",
    )
}

fn hinted_scan(scan: r::Scan, hints: Vec<r::ResolvedOption>) -> r::Scan {
    if hints.is_empty() {
        return scan;
    }
    let column_list = scan.column_list().to_vec();
    let mut hinted = project_scan(scan, Vec::new(), column_list);
    hinted.set_hint_list(hints);
    hinted
}

impl Analyzer<'_> {
    pub(super) fn resolve_select(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
        query_alias: &str,
        force_output_columns: bool,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.in_own_select_projects(|analyzer| {
            analyzer.resolve_select_own_projects(
                select,
                order_by,
                limit_offset,
                query_alias,
                force_output_columns,
            )
        })
    }

    pub(super) fn in_own_select_projects<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let mut projects = std::mem::take(&mut self.select_projects);
        let result = f(self);
        // Swapping back, unlike assigning, adds no temporary copy to this recursive
        // frame in unoptimized builds.
        std::mem::swap(&mut self.select_projects, &mut projects);
        result
    }

    #[inline(never)]
    fn filter_by_where_clause(
        &mut self,
        input: r::Scan,
        pred_ast: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Scan> {
        let resolved = self.resolve_expr_in_clause("WHERE clause", pred_ast, scope)?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", pred_ast.span())?;
        Ok(wrap_in_filter(input, predicate))
    }

    fn resolve_select_own_projects(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
        query_alias: &str,
        force_output_columns: bool,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.skip_clauses_in_prefetch(select);
        let hints = self.resolve_hint(select.hint.as_ref())?;
        let privacy_mode = self.resolve_select_with_mode(select)?;

        let (input, scope) = match &select.from {
            None => {
                reject_no_from_clauses(select, order_by)?;
                (
                    r::Scan::SingleRow,
                    Scope::empty().correlated_by(self.correlation.clone()),
                )
            }
            Some(from) => self.resolve_from(from)?,
        };

        self.resolve_select_from_input(
            select,
            order_by,
            limit_offset,
            query_alias,
            force_output_columns,
            SelectInput {
                scan: input,
                scope,
                hints,
                privacy_mode,
            },
        )
    }

    fn resolve_select_from_input(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
        query_alias: &str,
        force_output_columns: bool,
        mut input: SelectInput,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        if let Some(pred_ast) = select.where_clause.as_ref().map(|w| &w.expr) {
            input.scan = self.filter_by_where_clause(input.scan, pred_ast, &input.scope)?;
        }

        let has_from = select.from.is_some();
        let mut privacy_list_rejection = None;
        if has_from {
            let privacy_options = match input.privacy_mode {
                Some(mode) => {
                    let options = self.resolve_privacy_options(
                        select.with_modifier.as_ref(),
                        mode,
                        &input.scope,
                    )?;
                    self.note_privacy_option_rejection(mode, select, &input.scan, &options);
                    options
                }
                None => PrivacyOptions::default(),
            };
            privacy_list_rejection = privacy_options.list_rejection;
            self.begin_aggregation(
                &input.scope,
                input.privacy_mode,
                privacy_options.resolved,
                super::aggregate::AggregationOutput::Sql,
            );
        }
        self.begin_analytic();
        if let Some(window_clause) = &select.window_clause {
            self.set_window_clause(window_clause)?;
        }

        let resolved_items = self.resolve_select_list(
            select,
            &input.scope,
            SelectForm::query(has_from),
            SelectListContext {
                query_alias,
                has_tail: select.having.is_some() || select.qualify.is_some() || order_by.is_some(),
                force_output_columns,
            },
        )?;
        self.finish_select_from_input(
            select,
            order_by,
            limit_offset,
            input,
            resolved_items,
            privacy_list_rejection,
        )
    }

    fn finish_select_from_input(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        limit_offset: Option<&ast::LimitOffset>,
        input: SelectInput,
        resolved_items: Vec<SelectOutput>,
        privacy_list_rejection: Option<Error>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let scan = wrap_in_project(
            input.scan,
            std::mem::take(&mut self.select_projects.before_aggregation),
        );
        if let Some(mode) = input.privacy_mode {
            reject_privacy_query_without_grouping(select, mode, self.aggregates())?;
        }
        let (mut scan, names) = self.add_remaining_scans_for_select(
            scan,
            resolved_items,
            Vec::new(),
            false,
            SelectTail {
                distinct: select.distinct.then_some(SelectDistinct::Sql),
                having: select.having.as_ref(),
                qualify: select.qualify.as_ref(),
                order_by,
                ..SelectTail::default()
            },
            &input.scope,
        )?;
        if let Some(rejection) = privacy_list_rejection {
            return Err(rejection);
        }
        if let Some(limit_offset) = limit_offset {
            scan = self.resolve_limit_offset_scan(scan, limit_offset, &Scope::empty())?;
        }
        let (scan, namelist) = self.finish_select_scans(scan, names, select.select_as.as_ref())?;
        Ok((hinted_scan(scan, input.hints), namelist))
    }

    pub(super) fn resolve_select_over(
        &mut self,
        select: &ast::Select,
        input: r::Scan,
        scope: &Scope,
        form: SelectForm,
        query_alias: &str,
        kept_input_columns: Vec<NamedColumn>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.in_own_select_projects(|analyzer| {
            analyzer.resolve_select_over_own_projects(
                select,
                input,
                scope,
                form,
                query_alias,
                kept_input_columns,
            )
        })
    }

    fn resolve_select_over_own_projects(
        &mut self,
        select: &ast::Select,
        input: r::Scan,
        scope: &Scope,
        form: SelectForm,
        query_alias: &str,
        kept_input_columns: Vec<NamedColumn>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.begin_aggregation(
            scope,
            None,
            Vec::new(),
            super::aggregate::AggregationOutput::Sql,
        );
        self.begin_analytic();
        if let Some(window_clause) = &select.window_clause {
            self.set_window_clause(window_clause)?;
        }
        let resolved_items = self.resolve_select_list(
            select,
            scope,
            form,
            SelectListContext {
                query_alias,
                has_tail: false,
                force_output_columns: false,
            },
        )?;
        let kept_input_columns = if form.is_pipe_aggregate {
            std::mem::take(&mut self.select_projects.pipe_aggregate_group_columns)
        } else {
            kept_input_columns
        };
        let input = wrap_in_project(
            input,
            std::mem::take(&mut self.select_projects.before_aggregation),
        );
        let (scan, names) = self.add_remaining_scans_for_select(
            input,
            resolved_items,
            kept_input_columns,
            form.nothing_computed_leaves_the_input_scan,
            SelectTail {
                distinct: select.distinct.then_some(SelectDistinct::Sql),
                ..SelectTail::default()
            },
            scope,
        )?;
        let (scan, names) = self.finish_select_scans(scan, names, select.select_as.as_ref())?;
        let scan = if form.is_pipe_aggregate {
            pipe::pipe_aggregate_ordering(
                select,
                scan,
                &names,
                &self.select_projects.column_widths,
            )?
        } else {
            scan
        };
        Ok((scan, names))
    }

    fn finish_select_scans(
        &mut self,
        scan: r::Scan,
        namelist: Vec<NamedColumn>,
        select_as: Option<&ast::SelectAs>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        match select_as {
            None => Ok((scan, namelist)),
            Some(select_as) => self.resolve_select_as(select_as, scan, namelist),
        }
    }

    fn finalize_select_item(
        &mut self,
        name: Arc<str>,
        name_is_written: bool,
        expr: r::Expr,
        query_alias: &str,
        force_output_column: bool,
        source_span: Span,
    ) -> SelectOutput {
        let findings = self.expr_findings(&expr);
        let (column, computed) = if force_output_column {
            let column = self.new_column_for_expr(query_alias, Arc::clone(&name), &expr);
            let computed = Some(r::ComputedColumn {
                column: column.clone(),
                expr,
            });
            (column, computed)
        } else {
            self.passthrough_or_compute(expr, query_alias, Arc::clone(&name))
        };
        if computed
            .as_ref()
            .is_some_and(|computed| matches!(computed.expr, r::Expr::Literal { .. }))
        {
            self.literal_column_spans.insert(column.id, source_span);
        }
        SelectOutput {
            findings,
            named: if name_is_written {
                NamedColumn::explicit(name, column)
            } else {
                NamedColumn::implicit(name, column)
            },
            computed,
            source_span,
            distinct_source: None,
        }
    }

    fn take_select_columns_without_analytic(
        &self,
        exprs: &mut Vec<r::ComputedColumn>,
    ) -> Vec<r::ComputedColumn> {
        let (without, with) = std::mem::take(exprs)
            .into_iter()
            .partition(|cc| !self.reads_analytic(&cc.expr));
        *exprs = with;
        without
    }

    pub(super) fn resolve_select_list(
        &mut self,
        select: &ast::Select,
        scope: &Scope,
        form: SelectForm,
        context: SelectListContext<'_>,
    ) -> Result<Vec<SelectOutput>> {
        let enclosing = std::mem::replace(
            &mut self.select_projects.subqueries,
            super::expr::subquery::SelectSubqueries::recording(select_may_resolve_twice(
                select, form,
            )),
        );
        let result = self
            .resolve_select_list_first_pass(select, scope, form)
            .and_then(|items| {
                self.select_projects.subqueries.pause();
                self.resolve_select_list_after_first_pass(select, scope, form, context, items)
            });
        self.select_projects.subqueries = enclosing;
        result
    }

    fn resolve_select_list_first_pass<'a>(
        &mut self,
        select: &'a ast::Select,
        scope: &Scope,
        form: SelectForm,
    ) -> Result<Vec<SelectItem<'a>>> {
        let mut items: Vec<SelectItem<'_>> = Vec::new();
        for (i, col) in select.select_list.iter().enumerate() {
            let before = items.len();
            match col {
                ast::SelectColumn::Expr { .. } => {
                    self.resolve_select_expression_column(select, col, i, scope, form, &mut items)
                }
                _ => self.resolve_select_star_column(col, scope, form, &mut items),
            }?;
            self.reject_items_missing_required_call(form, &items[before..])?;
            if form.is_pipe_aggregate {
                self.select_projects
                    .column_widths
                    .push(items.len() - before);
            }
        }

        Ok(items)
    }

    fn resolve_select_star_column<'a>(
        &mut self,
        column: &'a ast::SelectColumn,
        scope: &Scope,
        form: SelectForm,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        match column {
            ast::SelectColumn::Star { span } => {
                reject_star_without_columns(form.over_an_input_table, scope, *span)?;
                self.expand_star(
                    *span,
                    "*",
                    &scope.columns,
                    &mut StarReplacements::default(),
                    items,
                )
            }
            ast::SelectColumn::StarWithModifiers { modifiers, span } => {
                reject_star_without_columns(form.over_an_input_table, scope, *span)?;
                let mut replacements = self.resolve_star_modifiers(
                    modifiers,
                    scope,
                    StarDomain::columns(&scope.columns),
                    form,
                )?;
                self.expand_star(*span, "*", &scope.columns, &mut replacements, items)
            }
            ast::SelectColumn::DotStar { expr, span } => {
                self.resolve_dot_star(expr, None, *span, scope, form, items)
            }
            ast::SelectColumn::DotStarWithModifiers {
                expr,
                modifiers,
                span,
            } => self.resolve_dot_star(expr, Some(modifiers), *span, scope, form, items),
            ast::SelectColumn::Expr { .. } => {
                unreachable!("expression columns resolve without star expansion")
            }
        }
    }

    fn resolve_select_expression_column<'a>(
        &mut self,
        select: &'a ast::Select,
        column: &'a ast::SelectColumn,
        index: usize,
        scope: &Scope,
        form: SelectForm,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        let ast::SelectColumn::Expr { expr, alias, .. } = column else {
            unreachable!("only an expression column reaches this resolver");
        };
        if let ast::Expr::Unpack { span, .. } = expr.unparenthesized() {
            return Err(Error::feature_not_enabled(
                Some(*span),
                "COLUMN_LIST_SPEC feature is not enabled",
            ));
        }
        if form.requires_column_names && alias.is_none() && !names_itself(expr) {
            return Err(unnamed_column(column.span()));
        }
        let name = output_name(alias.as_ref().map(|a| &a.name), expr, index);
        let group_by_modifier_findings = group_by_modifier_findings(expr, self.src);
        let resolved = if group_by_modifier_findings.is_some() && select.group_by.is_some() {
            self.mark_deferred_aggregation();
            types::lit(r::Value::Null, Type::Int64)
        } else {
            self.in_context(form.select_context(&name, Some(expr), false, false), |a| {
                a.resolve_expr(expr, scope)
            })?
        };
        items.push(SelectItem {
            name,
            resolved,
            kind: SelectItemKind::Expr {
                ast: expr,
                group_by_modifier_findings,
                is_dot_star_replacement: false,
            },
        });
        Ok(())
    }

    fn resolve_select_list_after_first_pass(
        &mut self,
        select: &ast::Select,
        scope: &Scope,
        form: SelectForm,
        context: SelectListContext<'_>,
        mut items: Vec<SelectItem<'_>>,
    ) -> Result<Vec<SelectOutput>> {
        let SelectListContext {
            query_alias,
            has_tail,
            force_output_columns,
        } = context;
        if let Some(qualify) = &select.qualify
            && !(select.group_by.is_some() || self.aggregates())
        {
            self.qualify_pre_pass(qualify, scope, &items, query_alias)?;
        }

        let mut distinct_sources = if select.distinct && has_tail {
            items
                .iter()
                .map(|item| item.resolved.clone())
                .collect::<Vec<_>>()
                .into_iter()
        } else {
            Vec::new().into_iter()
        };

        if has_tail && (select.group_by.is_some() || self.aggregates()) {
            self.precompute_before_aggregation(&mut items);
        }

        if let Some(group_by) = &select.group_by {
            self.resolve_group_by(group_by, scope, &items, form.is_pipe_aggregate)?;
            for item in &mut items {
                if let SelectItemKind::Expr {
                    ast,
                    group_by_modifier_findings: Some(_),
                    ..
                } = item.kind
                {
                    item.resolved = self.in_context(
                        form.select_context(&item.name, Some(ast), false, false),
                        |analyzer| analyzer.resolve_expr(ast, scope),
                    )?;
                }
            }
        }

        let aggregating = self.aggregates();
        if !aggregating {
            let resolved_again = self.has_analytic();
            if resolved_again {
                self.begin_analytic_select_list_again();
            }
            let force_output_columns = force_output_columns && !resolved_again;
            let mut finalized = Vec::with_capacity(items.len());
            for mut item in items {
                if resolved_again {
                    self.resolve_analytic_select_item_again(form, &mut item, scope)?;
                } else {
                    self.retain_dot_star_first_pass(&item);
                }
                let source_span = item.expression_span();
                let name_is_written = item.name_is_written();
                let mut output = self.finalize_select_item(
                    item.name,
                    name_is_written,
                    item.resolved,
                    query_alias,
                    force_output_columns,
                    source_span,
                );
                output.distinct_source = distinct_sources.next();
                finalized.push(output);
            }
            self.retain_select_analytics(&finalized);
            self.reject_window_without_surviving_calls(form)?;
            return Ok(finalized);
        }
        self.select_projects.subqueries.replay(
            self.aggregation
                .iter()
                .flat_map(super::aggregate::Aggregation::retained_expressions)
                .chain(
                    self.select_projects
                        .before_aggregation
                        .iter()
                        .map(|computed| &computed.expr),
                )
                .chain(
                    self.select_projects
                        .after_aggregation
                        .iter()
                        .map(|computed| &computed.expr),
                ),
            false,
        );
        self.reset_analytic();
        let mut resolved = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let name = Arc::clone(&item.name);
            let expr = self.in_context(
                form.select_context(&name, item.ast(), true, aggregating),
                |a| {
                    if let Some(expr) = a.resolve_dot_star_second_pass(item, scope)? {
                        Ok(expr)
                    } else {
                        a.second_pass_item(index, item, scope)
                    }
                },
            )?;
            let mut output = self.finalize_select_item(
                name,
                item.name_is_written(),
                expr,
                query_alias,
                false,
                item.expression_span(),
            );
            if let SelectItemKind::Star {
                dot_star_source: Some(source),
                ..
            } = &item.kind
            {
                output.findings = source.findings;
            }
            output.distinct_source = distinct_sources.next();
            resolved.push(output);
        }
        self.reject_window_without_surviving_calls(form)?;
        self.aggregate_argument_scope(&items, &resolved);
        Ok(resolved)
    }

    /// Starts resolving a SELECT list with analytic calls but no aggregation a second time, as
    /// GoogleSQL does: the analytic calls of the first pass are dropped, and each expression and
    /// dot-star source resolves again before its output column is made, so the analytic scan
    /// computes the second pass's calls.
    fn begin_analytic_select_list_again(&mut self) {
        self.select_projects.subqueries.replay(
            self.select_projects
                .before_aggregation
                .iter()
                .chain(&self.select_projects.after_analytic)
                .map(|computed| &computed.expr),
            true,
        );
        self.reset_analytic();
    }

    fn resolve_analytic_select_item_again(
        &mut self,
        form: SelectForm,
        item: &mut SelectItem<'_>,
        scope: &Scope,
    ) -> Result<()> {
        let top_level = item.ast();
        let context = form.select_context(&item.name, top_level, false, false);
        let again = self.in_context(context, |a| match top_level {
            Some(ast) => a.resolve_expr(ast, scope).map(Some),
            None => a.resolve_dot_star_second_pass(item, scope),
        })?;
        if let Some(again) = again {
            item.resolved = again;
        }
        Ok(())
    }

    fn reject_window_without_surviving_calls(&self, form: SelectForm) -> Result<()> {
        if matches!(
            form.every_item_must_contain,
            EveryItemMustContain::AWindowFunction
        ) && !self.has_analytic()
        {
            return Err(Error::unsupported(
                "pipe WINDOW whose expansions replace every window result",
            ));
        }
        Ok(())
    }

    fn reject_items_missing_required_call(
        &self,
        form: SelectForm,
        items: &[SelectItem<'_>],
    ) -> Result<()> {
        if matches!(form.every_item_must_contain, EveryItemMustContain::Anything) {
            return Ok(());
        }
        for item in items {
            if item.calls_group_by_modifiers()
                || matches!(
                    item.kind,
                    SelectItemKind::Expr {
                        is_dot_star_replacement: true,
                        ..
                    }
                )
            {
                continue;
            }
            let findings = self.select_item_findings(item);
            if let Some(message) = form.every_item_must_contain.missing_from(findings) {
                return Err(Error::invalid_clause(Some(item.span()), message));
            }
        }
        Ok(())
    }

    fn qualify_pre_pass(
        &mut self,
        qualify: &ast::Qualify,
        scope: &Scope,
        items: &[SelectItem<'_>],
        query_alias: &str,
    ) -> Result<()> {
        let mut aliases: Vec<NamedColumn> = Vec::with_capacity(items.len());
        for item in items {
            if is_internal_alias(&item.name) {
                continue;
            }
            let name = Arc::clone(&item.name);
            let column = match &item.resolved {
                r::Expr::ColumnRef { column, .. } => column.clone(),
                expr => self.new_column(query_alias, Arc::clone(&name), expr.ty().clone()),
            };
            aliases.push(NamedColumn::explicit(name, column));
        }
        let qualify_scope = scope.with_select_aliases(&Rc::new(NameList::new(aliases)));
        let context = ExprContext {
            clause: "SELECT",
            allows_aggregation: true,
            analytic: AnalyticContext::Allowed,
            post_group_by: false,
            ..ExprContext::default()
        };
        let analytic_checkpoint = self.analytic.checkpoint();
        let resolved = self.in_context(context, |a| a.resolve_expr(&qualify.expr, &qualify_scope));
        self.analytic.restore(analytic_checkpoint);
        self.clear_after_qualify_pre_pass();
        resolved.map(|_| ())
    }

    pub(super) fn add_remaining_scans_for_select(
        &mut self,
        input: r::Scan,
        resolved_items: Vec<SelectOutput>,
        kept_input_columns: Vec<NamedColumn>,
        nothing_computed_leaves_the_input_scan: bool,
        tail: SelectTail<'_>,
        scope: &Scope,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let SelectTail {
            distinct: distinct_form,
            having,
            qualify,
            order_by,
            ordinals,
        } = tail;
        let distinct = distinct_form.is_some();
        let resolved_item_count = resolved_items.len() + kept_input_columns.len();
        let mut exprs = Vec::with_capacity(resolved_item_count);
        let mut select_columns: Vec<NamedColumn> = Vec::with_capacity(resolved_item_count);
        let mut findings: Vec<(usize, Findings)> = Vec::with_capacity(resolved_item_count);
        let kept_input_column_count = kept_input_columns.len();
        let mut item_spans: Vec<Span> =
            Vec::with_capacity(if distinct { resolved_items.len() } else { 0 });
        let mut distinct_sources = Vec::new();
        if distinct && order_by.is_some() {
            distinct_sources.extend(
                kept_input_columns
                    .iter()
                    .map(|named| r::Expr::local_column_ref(named.column.clone())),
            );
        }
        select_columns.extend(kept_input_columns);
        for item in resolved_items {
            distinct_sources.extend(item.distinct_source);
            findings.push((item.named.column.id, item.findings));
            if distinct {
                item_spans.push(item.source_span);
            }
            if let Some(computed) = item.computed {
                exprs.push(computed);
            }
            select_columns.push(item.named);
        }
        let mut select_columns: SharedNames = Rc::new(NameList::new(select_columns));

        self.recorded_column_access
            .extend(select_columns.iter().map(|sc| sc.column.id));

        let saved_findings = std::mem::replace(&mut self.select_findings, findings);
        let tail_predicates = (|analyzer: &mut Self| {
            let having_predicate = having
                .map(|h| {
                    let having_scope = scope.with_select_aliases(&select_columns);
                    analyzer.resolve_having(h, &having_scope)
                })
                .transpose()?;

            let qualify_predicate = qualify
                .map(|q| {
                    let qualify_scope = scope.with_select_aliases(&select_columns);
                    analyzer.resolve_qualify(q, &qualify_scope)
                })
                .transpose()?;

            let order = (!distinct)
                .then_some(order_by)
                .flatten()
                .map(|ob| {
                    let aggregating = analyzer.aggregates();
                    let context = ExprContext {
                        clause: "ORDER BY clause",
                        allows_aggregation: true,
                        analytic: AnalyticContext::Allowed,
                        post_group_by: aggregating,
                        ..ExprContext::default()
                    };
                    analyzer.disable_named_windows("ORDER BY clause");
                    let plan = analyzer.in_context(context, |a| a.resolve_order_by(ob, scope, &select_columns, ordinals))?;
                    if !aggregating && analyzer.aggregates() {
                        return Err(Error::invalid_clause(
                            Some(ob.span),
                            "The ORDER BY clause only allows aggregation if GROUP BY or SELECT list aggregation is present",
                        ));
                    }
                    Ok(plan)
                })
                .transpose()?;
            Ok::<_, Error>((having_predicate, qualify_predicate, order))
        })(self);
        self.select_findings = saved_findings;
        let (having_predicate, qualify_predicate, order) = tail_predicates?;

        let mut input = self.finish_aggregation(input)?;
        input = wrap_in_project(
            input,
            std::mem::take(&mut self.select_projects.after_aggregation),
        );

        if let Some(predicate) = having_predicate {
            let below = self.take_select_columns_without_analytic(&mut exprs);
            input = wrap_in_sorted_project(input, below);
            input = wrap_in_filter(input, predicate);
        }

        if self.has_analytic() {
            let below = self.take_select_columns_without_analytic(&mut exprs);
            input = wrap_in_sorted_project(input, below);
        }
        input = self.finish_analytic(input)?;
        input = wrap_in_project(
            input,
            std::mem::take(&mut self.select_projects.after_analytic),
        );

        if let Some(predicate) = qualify_predicate {
            input = wrap_in_project(input, std::mem::take(&mut exprs));
            input = wrap_in_filter(input, predicate);
        }

        if distinct {
            input = wrap_in_project(input, std::mem::take(&mut exprs));
            let (producer, clause) = match distinct_form.expect("a DISTINCT form is present") {
                SelectDistinct::Sql => (DISTINCT_PRODUCER, "SELECT DISTINCT"),
                SelectDistinct::Graph { clause, producer } => (producer, clause),
            };
            let (scan, remapped) = self.distinct_aggregate(
                input,
                &select_columns,
                producer,
                DistinctSite::SelectList {
                    kept_input_column_count,
                    item_spans: &item_spans,
                    clause,
                },
            )?;
            input = scan;
            select_columns = Rc::new(NameList::new(remapped));
        }

        let order = if distinct {
            order_by
                .map(|ob| {
                    self.resolve_order_by_after_distinct(
                        ob,
                        scope,
                        &select_columns,
                        distinct_sources,
                        ordinals,
                    )
                })
                .transpose()?
        } else {
            order
        };

        let column_list: Vec<r::ResolvedColumn> =
            select_columns.iter().map(|sc| sc.column.clone()).collect();

        let query = match order {
            None if distinct => input,
            None if exprs.is_empty() && nothing_computed_leaves_the_input_scan => input,
            None => project_scan(input, exprs, column_list),
            Some(plan) => wrap_in_order_by(wrap_in_project(input, exprs), plan, column_list),
        };

        Ok((query, Rc::unwrap_or_clone(select_columns).into_entries()))
    }

    pub(super) fn distinct_aggregate(
        &mut self,
        input: r::Scan,
        names: &[NamedColumn],
        producer: &'static str,
        site: DistinctSite<'_>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let mut group_by_list: Vec<r::ComputedColumn> = Vec::new();
        let mut remapped = Vec::with_capacity(names.len());
        let mut by_input: FastMap<usize, r::ResolvedColumn> = FastMap::default();

        for (index, named) in names.iter().enumerate() {
            if let Some(description) = types::ungroupable_description(&named.column.ty) {
                return Err(site.rejection(index, named, &description));
            }
            let output = match by_input.entry(named.column.id) {
                std::collections::hash_map::Entry::Occupied(known) => known.get().clone(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let column = self.new_column_with_collation(
                        producer,
                        Arc::clone(&named.column.name),
                        named.column.ty.clone(),
                        named.column.collation.clone(),
                    );
                    group_by_list.push(r::ComputedColumn {
                        column: column.clone(),
                        expr: r::Expr::local_column_ref(named.column.clone()),
                    });
                    slot.insert(column).clone()
                }
            };
            remapped.push(named.with_column(output));
        }

        let column_list: Vec<_> = group_by_list.iter().map(|key| key.column.clone()).collect();
        self.recorded_column_access
            .extend(column_list.iter().map(|column| column.id));
        Ok((
            r::Scan::Aggregate(Box::new(r::AggregateScan {
                hint_list: Vec::new(),
                input: r::ScanSpine::new(input),
                base: r::AggregateBase {
                    group_by_list,
                    aggregate_list: Vec::new(),
                    grouping_set_list: Vec::new(),
                    grouping_call_list: Vec::new(),
                    column_list,
                },
            })),
            remapped,
        ))
    }
}
