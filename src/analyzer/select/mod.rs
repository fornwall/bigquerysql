pub(super) mod dot_star;
pub(super) mod select_as;
pub(super) mod star;

use super::aggregate::{AggregationOutput, PrivacyMode};
use super::expr::name::implicit_field_name;
use super::index::Named;
use super::order_by::{OrderByOrdinals, OrderByPlan};
use super::privacy::reject_privacy_query_without_grouping;
use super::{
    AnalyticContext, Analyzer, DeferredDotStar, ExprContext, NameList, NamedColumn, Scope,
    SharedNames, is_internal_alias, project_scan, types, wrap_in_filter, wrap_in_order_by,
    wrap_in_project,
};
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, FunctionKind};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use star::{StarNames, StarReplacements, reject_star_without_columns};
use std::rc::Rc;
use std::sync::Arc;

/// What a select list and the clauses after it resolve over.
pub(super) struct SelectInput<'a> {
    pub(super) kind: SelectKind,
    pub(super) scan: r::Scan,
    pub(super) scope: &'a Scope,
    /// Input columns that stay ahead of the list's own.
    pub(super) kept_columns: Vec<NamedColumn>,
    /// The producer of the columns the list computes.
    pub(super) query_alias: &'a str,
    /// Whether every item computes a column, even one that passes an input column through.
    pub(super) force_output_columns: bool,
    pub(super) privacy: Option<(PrivacyMode, Vec<r::ResolvedOption>)>,
}

#[derive(Default)]
pub(super) struct SelectProjects {
    pub(super) before_aggregation: Vec<r::ComputedColumn>,
    pub(super) after_aggregation: Vec<r::ComputedColumn>,
    pub(super) after_analytic: Vec<r::ComputedColumn>,
    pub(super) column_widths: Vec<usize>,
    pub(super) pipe_aggregate_group_columns: Vec<NamedColumn>,
    /// The first pass's expressions, which an ORDER BY after DISTINCT may repeat.
    distinct_sources: Vec<r::Expr>,
    pub(super) subqueries: super::expr::subquery::SelectSubqueries,
}

/// The kinds of call an expression makes, directly or through a column it reads.
#[derive(Clone, Copy, Default)]
pub(super) struct CallKinds {
    pub(super) aggregate: bool,
    pub(super) analytic: bool,
}

impl CallKinds {
    pub(super) fn any(self) -> bool {
        self.aggregate || self.analytic
    }
}

pub(super) struct SelectOutput {
    pub(super) named: NamedColumn,
    pub(super) calls: CallKinds,
    pub(super) computed: Option<r::ComputedColumn>,
    source_span: Span,
}

/// The query or operator a select list belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectKind {
    Query,
    QueryWithoutFrom,
    PipeSelect,
    PipeExtend,
    PipeWindow,
    PipeAggregate,
    GraphReturn,
    GraphWith,
}

impl SelectKind {
    pub(super) const fn clause(self) -> &'static str {
        match self {
            Self::Query => "SELECT",
            Self::QueryWithoutFrom => "SELECT without FROM clause",
            Self::PipeSelect => "pipe SELECT",
            Self::PipeExtend => "pipe EXTEND",
            Self::PipeWindow => "pipe WINDOW",
            Self::PipeAggregate => "pipe AGGREGATE",
            Self::GraphReturn => "Graph RETURN operator",
            Self::GraphWith => "Graph WITH operator",
        }
    }

    const fn second_pass_clause(self) -> &'static str {
        match self {
            Self::PipeAggregate => "AGGREGATE list",
            Self::GraphReturn | Self::GraphWith => self.clause(),
            _ => "SELECT list",
        }
    }

    const fn allows_aggregation(self) -> bool {
        matches!(
            self,
            Self::Query | Self::PipeAggregate | Self::GraphReturn | Self::GraphWith
        )
    }

    const fn allows_analytic(self) -> bool {
        !matches!(self, Self::QueryWithoutFrom | Self::PipeAggregate)
    }

    /// Whether the columns belong to a GQL operator. They need an alias or a path to name them,
    /// where SQL invents `$colN`, and an ORDER BY takes no ordinals.
    const fn is_graph(self) -> bool {
        matches!(self, Self::GraphReturn | Self::GraphWith)
    }

    const fn ordinals(self) -> OrderByOrdinals {
        if self.is_graph() {
            OrderByOrdinals::RejectedInGql
        } else {
            OrderByOrdinals::Allowed
        }
    }

    /// Whether a list that computes nothing leaves the input scan as it is.
    const fn keeps_input_scan(self) -> bool {
        matches!(
            self,
            Self::PipeExtend | Self::PipeWindow | Self::PipeAggregate
        )
    }

    /// The producer of the columns of a DISTINCT, and what is wrong with a type it cannot group.
    const fn distinct(self) -> (&'static str, &'static str) {
        match self {
            Self::GraphReturn => (
                super::graph::GRAPH_TABLE_PRODUCER,
                "cannot be used in RETURN DISTINCT",
            ),
            Self::GraphWith => ("$distinct", "cannot be used in WITH DISTINCT"),
            _ => ("$distinct", "cannot be used in SELECT DISTINCT"),
        }
    }

    /// The error for an item that lacks the call the operator exists for.
    pub(super) fn missing_call(self, calls: CallKinds) -> Option<&'static str> {
        match self {
            Self::PipeAggregate if !calls.aggregate => {
                Some("Pipe AGGREGATE cannot include non-aggregate expressions")
            }
            Self::PipeWindow if !calls.analytic => Some(
                "Pipe WINDOW expression must include a window function call (with an OVER clause)",
            ),
            _ => None,
        }
    }

    pub(super) fn expr_context(self) -> ExprContext {
        ExprContext {
            clause: self.clause(),
            is_pipe_aggregate: self == Self::PipeAggregate,
            allows_aggregation: self.allows_aggregation(),
            analytic: if self.allows_analytic() {
                AnalyticContext::Allowed
            } else {
                AnalyticContext::Forbidden
            },
            ..ExprContext::default()
        }
    }

    fn item_context(self, name: &Arc<str>, top_level: Option<&ast::Expr>) -> ExprContext {
        ExprContext {
            top_level_alias: Some(Arc::clone(name)),
            top_level_expr: top_level.map(ast::Expr::span),
            ..self.expr_context()
        }
    }
}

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
        /// only after the query's GROUP BY: what it calls, read from its syntax.
        group_by_modifier_calls: Option<CallKinds>,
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
                group_by_modifier_calls: Some(_),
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
}

/// What an expression that calls an aggregate with GROUP BY modifiers calls, read from its
/// syntax; `None` when it calls no such aggregate.
pub(super) fn group_by_modifier_calls(expr: &ast::Expr, src: &str) -> Option<CallKinds> {
    if !expr
        .span()
        .text(src)
        .as_bytes()
        .windows(b"group".len())
        .any(|window| window.eq_ignore_ascii_case(b"group"))
    {
        return None;
    }
    let mut has_group_by_modifiers = false;
    let mut analytic = false;
    let mut descendants = expr.descendants();
    while let Some(node) = descendants.next() {
        match node {
            Node::Query(_) => descendants.skip_children(),
            Node::Expr(ast::Expr::FunctionCall { modifiers, .. }) => {
                has_group_by_modifiers |= modifiers
                    .as_deref()
                    .is_some_and(|modifiers| modifiers.group_by.is_some());
            }
            Node::Expr(ast::Expr::AnalyticFunctionCall { .. }) => analytic = true,
            _ => {}
        }
    }
    has_group_by_modifiers.then_some(CallKinds {
        aggregate: true,
        analytic,
    })
}

/// Whether the SELECT list may resolve twice: an aggregating list resolves again after grouping,
/// and a list with analytic calls resolves again for its analytic scan.
fn select_may_resolve_twice(select: &ast::Select, kind: SelectKind) -> bool {
    if !kind.allows_aggregation() && !kind.allows_analytic() {
        return false;
    }
    if kind.allows_aggregation() && select.group_by.is_some() {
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
        Node::Expr(ast::Expr::FunctionCall { name, .. }) if kind.allows_aggregation() => {
            let [name] = name.names.as_slice() else {
                return true;
            };
            BuiltinFunction::lookup(&[name.as_str()])
                .is_none_or(|function| function.kind() == FunctionKind::Aggregate)
        }
        Node::Expr(ast::Expr::AnalyticFunctionCall { .. }) => kind.allows_analytic(),
        _ => false,
    })
}

fn reject_no_from_clauses(select: &ast::Select, order_by: Option<&ast::OrderBy>) -> Result<()> {
    if let Some(where_clause) = &select.where_clause {
        return Err(Error::invalid_clause(
            Some(where_clause.span),
            "Query without FROM clause cannot have a WHERE clause",
        ));
    }
    if select.distinct {
        return Err(Error::invalid_clause(
            Some(select.span),
            "Query without FROM clause cannot use SELECT DISTINCT",
        ));
    }
    for (span, what) in [
        (select.group_by.as_ref().map(|c| c.span), "a GROUP BY"),
        (select.having.as_ref().map(|c| c.span), "a HAVING"),
        (select.window_clause.as_ref().map(|c| c.span), "a WINDOW"),
        (order_by.map(|c| c.span), "an ORDER BY"),
        (select.qualify.as_ref().map(|c| c.span), "a QUALIFY"),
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
            analyzer.skip_clauses_in_prefetch(select);
            let hints = analyzer.resolve_hint(select.hint.as_ref())?;
            let privacy_mode = analyzer.resolve_select_with_mode(select)?;
            let (kind, scan, scope) = match &select.from {
                None => {
                    reject_no_from_clauses(select, order_by)?;
                    let scope = Scope::empty().correlated_by(analyzer.correlation.clone());
                    (SelectKind::QueryWithoutFrom, r::Scan::SingleRow, scope)
                }
                Some(from) => {
                    let (mut scan, scope) = analyzer.resolve_from(from)?;
                    if let Some(clause) = &select.where_clause {
                        scan = analyzer.filter_by_where_clause(scan, &clause.expr, &scope)?;
                    }
                    (SelectKind::Query, scan, scope)
                }
            };
            let mut privacy_list_error = None;
            let privacy = match privacy_mode.filter(|_| kind == SelectKind::Query) {
                Some(mode) => {
                    let options = analyzer.resolve_privacy_options(
                        select.with_modifier.as_ref(),
                        mode,
                        &scope,
                    )?;
                    analyzer.note_privacy_option_rejection(mode, select, &scan, &options);
                    privacy_list_error = options.list_rejection;
                    Some((mode, options.resolved))
                }
                None => None,
            };
            let input = SelectInput {
                kind,
                scan,
                scope: &scope,
                kept_columns: Vec::new(),
                query_alias,
                force_output_columns,
                privacy,
            };
            let (mut scan, names) = analyzer.resolve_select_over(select, order_by, input)?;
            if let Some(error) = privacy_list_error {
                return Err(error);
            }
            if let Some(limit_offset) = limit_offset {
                scan = analyzer.resolve_limit_offset_scan(scan, limit_offset)?;
            }
            let (scan, names) = match &select.select_as {
                None => (scan, names),
                Some(select_as) => analyzer.resolve_select_as(select_as, scan, names)?,
            };
            Ok((hinted_scan(scan, hints), names))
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

    /// Resolves the select list and, over its output, every later clause but LIMIT and SELECT AS.
    pub(super) fn resolve_select_over(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        mut input: SelectInput<'_>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let privacy_mode = input.privacy.as_ref().map(|(mode, _)| *mode);
        if input.kind != SelectKind::QueryWithoutFrom {
            let options = input.privacy.take().map_or_default(|(_, options)| options);
            let output = match input.kind {
                SelectKind::GraphReturn => AggregationOutput::GraphReturn,
                SelectKind::GraphWith => AggregationOutput::GraphWith,
                _ => AggregationOutput::Sql,
            };
            self.begin_aggregation(input.scope, privacy_mode, options, output);
        }
        self.begin_analytic();
        if let Some(window_clause) = &select.window_clause {
            self.set_window_clause(window_clause)?;
        }
        let items = self.resolve_select_list(select, order_by, &input)?;
        if input.kind == SelectKind::PipeAggregate {
            input.kept_columns =
                std::mem::take(&mut self.select_projects.pipe_aggregate_group_columns);
        }
        input.scan = wrap_in_project(
            input.scan,
            std::mem::take(&mut self.select_projects.before_aggregation),
        );
        if let Some(mode) = privacy_mode {
            reject_privacy_query_without_grouping(select, mode, self.aggregates())?;
        }
        self.finish_select(select, order_by, input, items)
    }

    fn finalize_select_item(
        &mut self,
        name: &Arc<str>,
        kind: &SelectItemKind<'_>,
        expr: r::Expr,
        query_alias: &str,
        force_output_column: bool,
    ) -> SelectOutput {
        let calls = self.expr_calls(&expr);
        let name = Arc::clone(name);
        let (column, computed) = if force_output_column {
            let column = self.new_column_for_expr(query_alias, Arc::clone(&name), &expr);
            let computed = r::ComputedColumn {
                column: column.clone(),
                expr,
            };
            (column, Some(computed))
        } else {
            self.passthrough_or_compute(expr, query_alias, Arc::clone(&name))
        };
        let (source_span, name_is_written) = match kind {
            SelectItemKind::Expr { ast, .. } => (ast.span(), true),
            SelectItemKind::Star {
                span,
                name_is_written,
                ..
            } => (*span, *name_is_written),
        };
        if let Some(computed) = &computed
            && matches!(computed.expr, r::Expr::Literal { .. })
        {
            self.literal_column_spans.insert(column.id, source_span);
        }
        SelectOutput {
            named: if name_is_written {
                NamedColumn::explicit(name, column)
            } else {
                NamedColumn::implicit(name, column)
            },
            calls,
            computed,
            source_span,
        }
    }

    /// Computes over `scan` the select columns in `exprs` that read no analytic call.
    fn project_select_columns_without_analytic(
        &self,
        scan: r::Scan,
        exprs: &mut Vec<r::ComputedColumn>,
    ) -> r::Scan {
        let (below, above) = std::mem::take(exprs)
            .into_iter()
            .partition(|computed| !self.reads_analytic(&computed.expr));
        *exprs = above;
        if below.is_empty() {
            return scan;
        }
        let mut column_list = scan.column_list().to_vec();
        column_list.extend(below.iter().map(|computed| computed.column.clone()));
        stable_sort::sort_by_key(&mut column_list, |column| column.id);
        project_scan(scan, below, column_list)
    }

    fn resolve_select_list(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        input: &SelectInput<'_>,
    ) -> Result<Vec<SelectOutput>> {
        let enclosing = std::mem::replace(
            &mut self.select_projects.subqueries,
            super::expr::subquery::SelectSubqueries::recording(select_may_resolve_twice(
                select, input.kind,
            )),
        );
        let result = self
            .resolve_select_list_first_pass(select, input.scope, input.kind)
            .and_then(|items| {
                self.select_projects.subqueries.pause();
                self.resolve_select_list_after_first_pass(select, order_by, input, items)
            });
        self.select_projects.subqueries = enclosing;
        result
    }

    fn resolve_select_list_first_pass<'a>(
        &mut self,
        select: &'a ast::Select,
        scope: &Scope,
        kind: SelectKind,
    ) -> Result<Vec<SelectItem<'a>>> {
        let mut items: Vec<SelectItem<'_>> = Vec::new();
        for (i, col) in select.select_list.iter().enumerate() {
            let before = items.len();
            match col {
                ast::SelectColumn::Expr { .. } => {
                    self.resolve_select_expression_column(select, col, i, scope, kind, &mut items)
                }
                _ => self.resolve_select_star_column(col, scope, kind, &mut items),
            }?;
            self.reject_items_missing_required_call(kind, &items[before..])?;
            if kind == SelectKind::PipeAggregate {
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
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        match column {
            ast::SelectColumn::Star { span } => {
                reject_star_without_columns(kind, scope, *span)?;
                self.expand_star(
                    *span,
                    "*",
                    &scope.columns,
                    StarReplacements::default(),
                    items,
                )
            }
            ast::SelectColumn::StarWithModifiers { modifiers, span } => {
                reject_star_without_columns(kind, scope, *span)?;
                let names = StarNames::of_columns(&scope.columns);
                let replacements = self.resolve_star_modifiers(modifiers, scope, &names, kind)?;
                self.expand_star(*span, "*", &scope.columns, replacements, items)
            }
            ast::SelectColumn::DotStar { expr, span } => {
                self.resolve_dot_star(expr, None, *span, scope, kind, items)
            }
            ast::SelectColumn::DotStarWithModifiers {
                expr,
                modifiers,
                span,
            } => self.resolve_dot_star(expr, Some(modifiers), *span, scope, kind, items),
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
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        let ast::SelectColumn::Expr { expr, alias, .. } = column else {
            unreachable!("only an expression column reaches this resolver");
        };
        if let ast::Expr::Unpack { span, .. } = expr.unparenthesized() {
            return Err(star::unpack_is_not_supported(*span));
        }
        if kind.is_graph() && alias.is_none() && !names_itself(expr) {
            return Err(unnamed_column(column.span()));
        }
        let name = output_name(alias.as_ref().map(|a| &a.name), expr, index);
        let group_by_modifier_calls = group_by_modifier_calls(expr, self.src);
        let resolved = if group_by_modifier_calls.is_some() && select.group_by.is_some() {
            self.mark_deferred_aggregation();
            types::lit(r::Value::Null, Type::Int64)
        } else {
            self.in_context(kind.item_context(&name, Some(expr)), |a| {
                a.resolve_expr(expr, scope)
            })?
        };
        items.push(SelectItem {
            name,
            resolved,
            kind: SelectItemKind::Expr {
                ast: expr,
                group_by_modifier_calls,
                is_dot_star_replacement: false,
            },
        });
        Ok(())
    }

    fn resolve_select_list_after_first_pass(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        input: &SelectInput<'_>,
        mut items: Vec<SelectItem<'_>>,
    ) -> Result<Vec<SelectOutput>> {
        let &SelectInput {
            kind,
            scope,
            query_alias,
            force_output_columns,
            ..
        } = input;
        if let Some(qualify) = &select.qualify
            && !(select.group_by.is_some() || self.aggregates())
        {
            self.qualify_pre_pass(qualify, scope, &items, query_alias)?;
        }

        if select.distinct && order_by.is_some() {
            self.select_projects.distinct_sources =
                items.iter().map(|item| item.resolved.clone()).collect();
        }

        if (order_by.is_some() || select.having.is_some() || select.qualify.is_some())
            && (select.group_by.is_some() || self.aggregates())
        {
            self.precompute_before_aggregation(&mut items);
        }

        if let Some(group_by) = &select.group_by {
            self.resolve_group_by(group_by, scope, &items, kind == SelectKind::PipeAggregate)?;
            for item in &mut items {
                if let SelectItemKind::Expr {
                    ast,
                    group_by_modifier_calls: Some(_),
                    ..
                } = item.kind
                {
                    item.resolved = self
                        .in_context(kind.item_context(&item.name, Some(ast)), |analyzer| {
                            analyzer.resolve_expr(ast, scope)
                        })?;
                }
            }
        }

        if !self.aggregates() {
            let resolve_again = self.has_analytic();
            if resolve_again {
                self.begin_analytic_select_list_again();
            }
            let force_output_columns = force_output_columns && !resolve_again;
            let mut outputs = Vec::with_capacity(items.len());
            for mut item in items {
                if resolve_again {
                    self.resolve_analytic_select_item_again(kind, &mut item, scope)?;
                } else {
                    self.retain_dot_star_first_pass(&item);
                }
                outputs.push(self.finalize_select_item(
                    &item.name,
                    &item.kind,
                    item.resolved,
                    query_alias,
                    force_output_columns,
                ));
            }
            self.retain_select_analytics(&outputs);
            self.reject_window_without_surviving_calls(kind)?;
            return Ok(outputs);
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
            let context = ExprContext {
                clause: kind.second_pass_clause(),
                post_group_by: true,
                ..kind.item_context(&item.name, item.ast())
            };
            let expr = self.in_context(context, |a| {
                match a.resolve_dot_star_second_pass(item, scope)? {
                    Some(expr) => Ok(expr),
                    None => a.second_pass_item(index, item, scope),
                }
            })?;
            let mut output =
                self.finalize_select_item(&item.name, &item.kind, expr, query_alias, false);
            if let SelectItemKind::Star {
                dot_star_source: Some(source),
                ..
            } = &item.kind
            {
                output.calls = source.calls;
            }
            resolved.push(output);
        }
        self.reject_window_without_surviving_calls(kind)?;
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
        kind: SelectKind,
        item: &mut SelectItem<'_>,
        scope: &Scope,
    ) -> Result<()> {
        let top_level = item.ast();
        let context = kind.item_context(&item.name, top_level);
        let again = self.in_context(context, |a| match top_level {
            Some(ast) => a.resolve_expr(ast, scope).map(Some),
            None => a.resolve_dot_star_second_pass(item, scope),
        })?;
        if let Some(again) = again {
            item.resolved = again;
        }
        Ok(())
    }

    fn reject_window_without_surviving_calls(&self, kind: SelectKind) -> Result<()> {
        if kind == SelectKind::PipeWindow && !self.has_analytic() {
            return Err(Error::unsupported(
                "pipe WINDOW whose expansions replace every window result",
            ));
        }
        Ok(())
    }

    fn reject_items_missing_required_call(
        &self,
        kind: SelectKind,
        items: &[SelectItem<'_>],
    ) -> Result<()> {
        if !matches!(kind, SelectKind::PipeAggregate | SelectKind::PipeWindow) {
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
            if let Some(message) = kind.missing_call(self.select_item_calls(item)) {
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
        let analytic = self.analytic.clone();
        let resolved = self.in_context(context, |a| a.resolve_expr(&qualify.expr, &qualify_scope));
        self.analytic = analytic;
        self.clear_after_qualify_pre_pass();
        resolved.map(|_| ())
    }

    /// Adds the scans of the clauses after the select list, whose `items` are resolved.
    fn finish_select(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        input: SelectInput<'_>,
        items: Vec<SelectOutput>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let SelectInput {
            kind, scan, scope, ..
        } = input;
        let mut exprs = Vec::with_capacity(items.len());
        let mut columns = input.kept_columns;
        columns.reserve_exact(items.len());
        let mut calls = Vec::new();
        let mut item_spans = Vec::new();
        for item in items {
            if order_by.is_some() || select.having.is_some() || select.qualify.is_some() {
                calls.push((item.named.column.id, item.calls));
            }
            if select.distinct {
                item_spans.push(item.source_span);
            }
            exprs.extend(item.computed);
            columns.push(item.named);
        }
        self.recorded_column_access
            .extend(columns.iter().map(|named| named.column.id));
        let mut columns: SharedNames = Rc::new(NameList::new(columns));

        let enclosing = std::mem::replace(&mut self.select_column_calls, calls);
        let clauses = self.resolve_clauses_over_select_list(
            select,
            order_by.filter(|_| !select.distinct),
            kind,
            scope,
            &columns,
        );
        self.select_column_calls = enclosing;
        let (having, qualify, mut order) = clauses?;

        let scan = self.finish_aggregation(scan)?;
        let mut scan = wrap_in_project(
            scan,
            std::mem::take(&mut self.select_projects.after_aggregation),
        );
        if let Some(predicate) = having {
            scan = self.project_select_columns_without_analytic(scan, &mut exprs);
            scan = wrap_in_filter(scan, predicate);
        }
        if self.has_analytic() {
            scan = self.project_select_columns_without_analytic(scan, &mut exprs);
        }
        scan = self.finish_analytic(scan)?;
        scan = wrap_in_project(
            scan,
            std::mem::take(&mut self.select_projects.after_analytic),
        );
        if let Some(predicate) = qualify {
            scan = wrap_in_project(scan, std::mem::take(&mut exprs));
            scan = wrap_in_filter(scan, predicate);
        }

        if select.distinct {
            scan = wrap_in_project(scan, std::mem::take(&mut exprs));
            let (producer, problem) = kind.distinct();
            let (distinct, distinct_columns) =
                self.distinct_aggregate(scan, &columns, producer, problem, |at| item_spans[at])?;
            scan = distinct;
            columns = Rc::new(NameList::new(distinct_columns));
            order = order_by
                .map(|order_by| {
                    let sources = std::mem::take(&mut self.select_projects.distinct_sources);
                    let ordinals = kind.ordinals();
                    self.resolve_order_by_after_distinct(
                        order_by, scope, &columns, sources, ordinals,
                    )
                })
                .transpose()?;
        }

        let column_list = || columns.iter().map(|named| named.column.clone()).collect();
        let scan = match order {
            Some(plan) => wrap_in_order_by(wrap_in_project(scan, exprs), plan, column_list()),
            None if select.distinct || exprs.is_empty() && kind.keeps_input_scan() => scan,
            None => project_scan(scan, exprs, column_list()),
        };
        Ok((scan, Rc::unwrap_or_clone(columns).into_entries()))
    }

    /// Resolves HAVING, QUALIFY and ORDER BY, which read the select list's `columns`.
    fn resolve_clauses_over_select_list(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        kind: SelectKind,
        scope: &Scope,
        columns: &SharedNames,
    ) -> Result<(Option<r::Expr>, Option<r::Expr>, Option<OrderByPlan>)> {
        let having = match &select.having {
            Some(having) => Some(self.resolve_having(having, &scope.with_select_aliases(columns))?),
            None => None,
        };
        let qualify = match &select.qualify {
            Some(qualify) => {
                Some(self.resolve_qualify(qualify, &scope.with_select_aliases(columns))?)
            }
            None => None,
        };
        let Some(order_by) = order_by else {
            return Ok((having, qualify, None));
        };
        let aggregating = self.aggregates();
        let context = ExprContext {
            clause: "ORDER BY clause",
            allows_aggregation: true,
            analytic: AnalyticContext::Allowed,
            post_group_by: aggregating,
            ..ExprContext::default()
        };
        self.disable_named_windows("ORDER BY clause");
        let plan = self.in_context(context, |a| {
            a.resolve_order_by(order_by, scope, columns, kind.ordinals())
        })?;
        if !aggregating && self.aggregates() {
            return Err(Error::invalid_clause(
                Some(order_by.span),
                "The ORDER BY clause only allows aggregation if GROUP BY or SELECT list \
                 aggregation is present",
            ));
        }
        Ok((having, qualify, Some(plan)))
    }

    /// Groups `input` by every column of `names`; `problem` ends the error for a type that cannot
    /// be grouped, at the position `at` gives for the column.
    pub(super) fn distinct_aggregate(
        &mut self,
        input: r::Scan,
        names: &[NamedColumn],
        producer: &'static str,
        problem: &str,
        at: impl Fn(usize) -> Span,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let mut group_by_list: Vec<r::ComputedColumn> = Vec::new();
        let mut remapped = Vec::with_capacity(names.len());
        let mut by_input: FastMap<usize, r::ResolvedColumn> = FastMap::default();

        for (index, named) in names.iter().enumerate() {
            if let Some(description) = types::ungroupable_description(&named.column.ty) {
                let name = if is_internal_alias(&named.name) {
                    &(index + 1).to_string()
                } else {
                    &*named.name
                };
                return Err(Error::type_mismatch(
                    Some(at(index)),
                    format!("Column {name} of type {description} {problem}"),
                ));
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
