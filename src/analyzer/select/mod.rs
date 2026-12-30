pub(super) mod dot_star;
pub(super) mod select_as;
pub(super) mod star;

use super::aggregate::PrivacyMode;
use super::expr::name::implicit_field_name;
use super::expr::subquery::SelectSubqueries;
use super::index::Named;
use super::order_by::{OrderByOrdinals, OrderByPlan};
use super::pipe::pipe_aggregate_ordering;
use super::privacy::reject_privacy_query_without_grouping;
use super::{
    AnalyticContext, Analyzer, DotStarSource, ExprContext, NamedColumn, QueryBlock, Scope,
    SharedNames, Stage, columns_of, is_internal_alias, no_columns, numbered_name, project_scan,
    shared_names, types, wrap_in_filter, wrap_in_order_by, wrap_in_project,
};
use crate::ascii::NameSet;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, FunctionKind};
use crate::hash::HashMap;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

/// What a select list and the clauses after it resolve over.
pub(super) struct SelectInput<'a> {
    pub(super) kind: SelectKind,
    pub(super) scan: r::Scan,
    pub(super) scope: &'a Scope,
    /// The producer of the columns the list computes.
    pub(super) query_alias: &'a str,
    /// Whether every item computes a column, even one that passes an input column through.
    pub(super) force_output_columns: bool,
    pub(super) privacy: Option<(PrivacyMode, Vec<r::ResolvedOption>)>,
}

/// A SELECT item as the subqueries of later items see it. BigQuery takes a path in a FROM clause
/// that starts with the name of such an item for an array, though the item itself is out of reach.
pub(super) struct EarlierItem {
    pub(super) name: Arc<str>,
    pub(super) has_alias: bool,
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

/// A resolved select list.
struct SelectOutput<'a> {
    items: Vec<SelectItem<'a>>,
    /// The column of each item, after the columns that stay ahead of the list's own.
    columns: Vec<NamedColumn>,
    computed: Vec<r::ComputedColumn>,
    /// The first pass's expressions, if an ORDER BY after DISTINCT may repeat them.
    distinct_sources: Vec<r::Expr>,
}

/// What the pass over QUALIFY ahead of the select list's second one leaves for the pass after it.
struct QualifyPrePass {
    subqueries: SelectSubqueries,
    /// The items whose alias stood for another column in this pass, and the ids of these columns.
    provisional: Vec<(usize, usize)>,
}

impl QualifyPrePass {
    /// The subqueries to reuse where the items of the select list have become `columns`.
    fn replay(self, columns: &[NamedColumn]) -> SelectSubqueries {
        let provisional = self.provisional.iter();
        let replaced = provisional.map(|&(at, id)| (id, columns[at].column.clone()));
        let replaced: Vec<_> = replaced.collect();
        let mut subqueries = self.subqueries;
        subqueries.replay(std::iter::empty(), &mut |subquery, variables| {
            subquery.read_selected(variables, &replaced);
            true
        });
        subqueries
    }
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
    ModelTransform,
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
            Self::ModelTransform => "TRANSFORM clause",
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

    /// The name of the GQL operator that the columns belong to, if one does. They need an alias or
    /// a path to name them, where SQL invents `$colN`, and an ORDER BY takes no ordinals.
    pub(super) const fn graph_operator(self) -> Option<&'static str> {
        match self {
            Self::GraphReturn => Some("RETURN"),
            Self::GraphWith => Some("WITH"),
            _ => None,
        }
    }

    const fn is_graph(self) -> bool {
        self.graph_operator().is_some()
    }

    const fn ordinals(self) -> OrderByOrdinals {
        if self.is_graph() {
            OrderByOrdinals::RejectedInGql
        } else {
            OrderByOrdinals::Allowed
        }
    }

    /// Whether the input's columns stay ahead of the list's own.
    pub(super) const fn keeps_input_columns(self) -> bool {
        matches!(self, Self::PipeExtend | Self::PipeWindow)
    }

    /// Whether a list that computes nothing leaves the input scan as it is.
    const fn keeps_input_scan(self) -> bool {
        self.keeps_input_columns() || matches!(self, Self::PipeAggregate)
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
            select_item: top_level.map(|expr| (expr.span(), Arc::clone(name))),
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
        /// The order that a pipe AGGREGATE gives the item.
        order: Option<&'a ast::GroupingItemOrder>,
        /// For an expression that calls an aggregate with GROUP BY modifiers, which resolves
        /// only after the query's GROUP BY: what it calls, read from its syntax.
        group_by_modifier_calls: Option<CallKinds>,
    },
    Star {
        span: crate::Span,
        is_explicit: bool,
        dot_star_source: Option<Rc<DotStarSource<'a>>>,
    },
}

impl Named for SelectItem<'_> {
    fn name(&self) -> &str {
        &self.name
    }
}

impl<'a> SelectItem<'a> {
    /// The expression the item was written as; `None` for a star's expansion.
    pub(super) fn ast(&self) -> Option<&'a ast::Expr> {
        match self.kind {
            SelectItemKind::Expr { ast, .. } => Some(ast),
            SelectItemKind::Star { .. } => None,
        }
    }

    pub(super) fn order(&self) -> Option<&'a ast::GroupingItemOrder> {
        match self.kind {
            SelectItemKind::Expr { order, .. } => order,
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

fn is_star_or_path(column: &ast::SelectColumn) -> bool {
    match column {
        ast::SelectColumn::Star(star) => star.expr.is_none() && star.modifiers.is_none(),
        ast::SelectColumn::Expr { expr, .. } => matches!(expr, ast::Expr::Path(_)),
    }
}

/// Whether the SELECT list may resolve twice: an aggregating list resolves again after grouping,
/// and a list with analytic calls resolves again for its analytic scan. What a FROM or WHERE
/// clause calls belongs to a subquery there.
fn select_may_resolve_twice(select: &ast::Select, kind: SelectKind) -> bool {
    if !kind.allows_aggregation() && !kind.allows_analytic() {
        return false;
    }
    if kind.allows_aggregation() && select.group_by.is_some() {
        return true;
    }
    if select.qualify.is_none() && select.select_list.iter().all(is_star_or_path) {
        return false;
    }
    let mut descendants = select.descendants();
    while let Some(node) = descendants.next() {
        let resolves_twice = match node {
            Node::FromClause(_) | Node::WhereClause(_) => {
                descendants.skip_children();
                false
            }
            Node::Expr(ast::Expr::FunctionCall { name, .. }) if kind.allows_aggregation() => {
                let [name] = name.names.as_slice() else {
                    return true;
                };
                BuiltinFunction::lookup(&[name.as_str()])
                    .is_none_or(|function| function.kind() == FunctionKind::Aggregate)
            }
            Node::Expr(ast::Expr::AnalyticFunctionCall { .. }) => kind.allows_analytic(),
            _ => false,
        };
        if resolves_twice {
            return true;
        }
    }
    false
}

fn reject_no_from_clauses(select: &ast::Select, order_by: Option<&ast::OrderBy>) -> Result<()> {
    if let Some(where_clause) = &select.where_clause {
        reject!(
            where_clause.span,
            "Query without FROM clause cannot have a WHERE clause"
        );
    }
    if select.distinct {
        reject!(
            select.span,
            "Query without FROM clause cannot use SELECT DISTINCT"
        );
    }
    for (span, what) in [
        (select.group_by.as_ref().map(|c| c.span), "a GROUP BY"),
        (select.having.as_ref().map(|c| c.span), "a HAVING"),
        (select.window_clause.as_ref().map(|c| c.span), "a WINDOW"),
        (order_by.map(|c| c.span), "an ORDER BY"),
        (select.qualify.as_ref().map(|c| c.span), "a QUALIFY"),
    ] {
        if let Some(span) = span {
            reject!(span, "Query without FROM clause cannot have {what} clause");
        }
    }
    Ok(())
}

pub(super) fn output_name(
    alias: Option<&ast::Identifier>,
    expr: &ast::Expr,
    index: usize,
) -> Arc<str> {
    alias.or_else(|| implicit_field_name(expr)).map_or_else(
        || numbered_name("$col", index + 1),
        |name| Arc::clone(&name.name),
    )
}

/// Whether a GQL output column without an alias takes its name from its expression: only a
/// path does, unlike in SQL, where a field access names its column too.
pub(super) fn names_itself(expr: &ast::Expr) -> bool {
    matches!(expr.unparenthesized(), ast::Expr::Path(_))
}

pub(super) fn unnamed_column(span: Span) -> Error {
    Error::name_not_found(span, "A name must be explicitly defined for this column")
}

pub(super) fn hinted_scan(scan: r::Scan, hints: Vec<r::ResolvedOption>) -> r::Scan {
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
    ) -> Result<(r::Scan, Scope)> {
        let hints = self.resolve_hint(select.hint.as_ref())?;
        let privacy_mode = self.privacy_mode_of(select)?;
        let (kind, scan, scope) = match &select.from {
            None => {
                reject_no_from_clauses(select, order_by)?;
                let scope = self.scope_of(no_columns());
                (SelectKind::QueryWithoutFrom, r::Scan::SingleRow, scope)
            }
            Some(from) => {
                let (mut scan, scope) = self.resolve_table_expr(&from.table)?;
                if let Some(clause) = &select.where_clause {
                    scan = self.filter_by_where_clause(scan, &clause.expr, &scope)?;
                }
                (SelectKind::Query, scan, scope)
            }
        };
        let mut privacy_list_error = None;
        let privacy = match privacy_mode {
            Some(mode) => {
                let mut options =
                    self.resolve_privacy_options(select.with_modifier.as_ref(), mode, &scope)?;
                self.defer_privacy_clause_error(mode, &scan, &mut options);
                privacy_list_error = options.list_error;
                Some((mode, options.resolved))
            }
            None => None,
        };
        let input = SelectInput {
            kind,
            scan,
            scope: &scope,
            query_alias,
            force_output_columns,
            privacy,
        };
        let (mut scan, names) = self.resolve_select_over(select, order_by, input)?;
        if let Some(error) = privacy_list_error {
            return Err(error);
        }
        if let Some(limit_offset) = limit_offset {
            scan = self.resolve_limit_offset_scan(scan, limit_offset)?;
        }
        let (scan, names) = match &select.select_as {
            None => (scan, names),
            Some(select_as) => self.resolve_select_as(select_as, scan, names)?,
        };
        Ok((hinted_scan(scan, hints), self.scope_of(names)))
    }

    #[inline(never)]
    fn filter_by_where_clause(
        &mut self,
        input: r::Scan,
        pred_ast: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Scan> {
        let resolved = self.resolve_expr_in("WHERE clause", pred_ast, scope)?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", pred_ast.span())?;
        Ok(wrap_in_filter(input, predicate))
    }

    /// Resolves the select list and, over its output, every later clause but LIMIT and SELECT AS.
    pub(super) fn resolve_select_over(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        mut input: SelectInput<'_>,
    ) -> Result<(r::Scan, SharedNames)> {
        let privacy_mode = input.privacy.as_ref().map(|(mode, _)| *mode);
        if input.kind != SelectKind::QueryWithoutFrom {
            let options = input.privacy.take().map_or_default(|(_, options)| options);
            let graph_operator = input.kind.graph_operator();
            self.begin_aggregation(input.scope, privacy_mode, options, graph_operator);
        }
        if let Some(window_clause) = &select.window_clause {
            self.set_window_clause(window_clause)?;
        }
        let items = self.resolve_select_items(select, &input)?;
        let output = self.resolve_select_list(select, order_by, &input, items)?;
        if input.kind == SelectKind::ModelTransform {
            self.check_model_columns(select, &output)?;
        }
        input.scan = wrap_in_project(
            input.scan,
            std::mem::take(&mut self.block.before_aggregation),
        );
        if let Some(mode) = privacy_mode {
            reject_privacy_query_without_grouping(select, mode, self.aggregates())?;
        }
        let selected = self.finish_select(select, order_by, input, output)?;
        self.block = QueryBlock::default();
        Ok(selected)
    }

    fn check_model_columns(&self, select: &ast::Select, output: &SelectOutput<'_>) -> Result<()> {
        let has_partitions = Node::Select(select).descendants().any(
            |node| matches!(node, Node::WindowSpecification(window) if window.partition_by.is_some()),
        );
        let mut names = NameSet::default();
        for (item, named) in output.items.iter().zip(&output.columns) {
            let at = item.span();
            if is_internal_alias(&named.name) {
                reject!(
                    at,
                    "Anonymous columns are disallowed in TRANSFORM clause. Please provide a column name"
                );
            }
            if !names.insert(&named.name) {
                reject!(
                    at,
                    "Duplicate column aliases are disallowed in TRANSFORM clause"
                );
            }
            if has_partitions && self.column_calls(&named.column).analytic {
                reject!(
                    at,
                    "Analytic functions with a non-empty OVER() clause are disallowed in the \
                     TRANSFORM clause"
                );
            }
        }
        Ok(())
    }

    fn finalize_select_item(
        &mut self,
        item: &SelectItem<'_>,
        expr: r::Expr,
        query_alias: &str,
        force_output_column: bool,
    ) -> (NamedColumn, Option<r::ComputedColumn>) {
        let calls = self.expr_calls(&expr);
        let name = Arc::clone(&item.name);
        let (column, computed) = if force_output_column {
            let computed = self.compute_column(query_alias, Arc::clone(&name), expr);
            (computed.column.clone(), Some(computed))
        } else {
            self.passthrough_or_compute(expr, query_alias, Arc::clone(&name))
        };
        self.note_column_calls(&column, calls);
        let is_explicit = match item.kind {
            SelectItemKind::Expr { .. } => true,
            SelectItemKind::Star { is_explicit, .. } => is_explicit,
        };
        if let Some(computed) = &computed
            && matches!(computed.expr, r::Expr::Literal { .. })
        {
            self.literal_column_spans.insert(column.id, item.span());
        }
        let named = if is_explicit {
            NamedColumn::explicit(name, column)
        } else {
            NamedColumn::implicit(name, column)
        };
        (named, computed)
    }

    /// Computes over `scan` the select columns in `exprs` that read no analytic call.
    fn project_select_columns_without_analytic(
        &self,
        scan: r::Scan,
        exprs: &mut Vec<r::ComputedColumn>,
    ) -> r::Scan {
        let (below, above) = std::mem::take(exprs)
            .into_iter()
            .partition(|computed| !self.expr_calls(&computed.expr).analytic);
        *exprs = above;
        if below.is_empty() {
            return scan;
        }
        let mut column_list = scan.column_list().to_vec();
        column_list.extend(below.iter().map(|computed| computed.column.clone()));
        stable_sort::sort_by_key(&mut column_list, |column| column.id);
        project_scan(scan, below, column_list)
    }

    /// The first pass over the select list, which resolves its items over the rows of the input.
    fn resolve_select_items<'s>(
        &mut self,
        select: &'s ast::Select,
        input: &SelectInput<'_>,
    ) -> Result<Vec<SelectItem<'s>>> {
        if select_may_resolve_twice(select, input.kind) {
            self.block.subqueries = SelectSubqueries::recording();
        }
        let mut items = Vec::with_capacity(select.select_list.len());
        // The items before the last one that may hold a subquery.
        let earlier_columns = match input.kind {
            SelectKind::Query | SelectKind::QueryWithoutFrom => {
                (select.select_list.iter()).rposition(|column| !is_star_or_path(column))
            }
            _ => None,
        };
        let earlier_columns = earlier_columns.unwrap_or(0);
        self.block.earlier_items.reserve_exact(earlier_columns);
        for (index, column) in select.select_list.iter().enumerate() {
            let before = items.len();
            self.resolve_select_column(select, column, index, input.scope, input.kind, &mut items)?;
            if index < earlier_columns {
                let has_alias = matches!(column, ast::SelectColumn::Expr { alias: Some(_), .. });
                let added = items[before..].iter();
                let added = added.map(|item: &SelectItem<'_>| EarlierItem {
                    name: Arc::clone(&item.name),
                    has_alias,
                });
                self.block.earlier_items.extend(added);
            }
        }
        self.block.earlier_items = Vec::new();
        self.block.subqueries.pause();
        Ok(items)
    }

    fn resolve_select_column<'a>(
        &mut self,
        select: &'a ast::Select,
        column: &'a ast::SelectColumn,
        index: usize,
        scope: &Scope,
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        match column {
            ast::SelectColumn::Star(star) => match &star.expr {
                Some(expr) => self.resolve_dot_star(star, expr, scope, kind, items),
                None => self.expand_star(star, None, scope, kind, items),
            },
            ast::SelectColumn::Expr {
                expr, alias, order, ..
            } => {
                if let ast::Expr::Unpack { span, .. } = expr.unparenthesized() {
                    return Err(star::unpack_is_not_supported(*span));
                }
                if kind.is_graph() && alias.is_none() && !names_itself(expr) {
                    return Err(unnamed_column(column.span()));
                }
                let name = output_name(alias.as_ref().map(|a| &a.name), expr, index);
                let group_by_modifier_calls = (select.group_by.is_some() || kind.is_graph())
                    .then(|| group_by_modifier_calls(expr, self.src))
                    .flatten();
                let resolved = if group_by_modifier_calls.is_some() {
                    self.mark_deferred_aggregation();
                    r::Expr::literal(r::Value::Null, Type::Int64)
                } else {
                    self.resolve_expr_in(kind.item_context(&name, Some(expr)), expr, scope)?
                };
                let item = SelectItem {
                    name,
                    resolved,
                    kind: SelectItemKind::Expr {
                        ast: expr,
                        order: order.as_ref(),
                        group_by_modifier_calls,
                    },
                };
                self.reject_missing_call(kind, &item)?;
                items.push(item);
                Ok(())
            }
        }
    }

    /// Resolves GROUP BY and, over its groups or for its analytic calls, the select list again.
    fn resolve_select_list<'s>(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        input: &SelectInput<'_>,
        mut items: Vec<SelectItem<'s>>,
    ) -> Result<SelectOutput<'s>> {
        let &SelectInput {
            kind,
            scope,
            query_alias,
            force_output_columns,
            ..
        } = input;
        let pre_pass = match &select.qualify {
            Some(qualify) if select.group_by.is_none() && !self.aggregates() => {
                Some(self.qualify_pre_pass(qualify, scope, &items, query_alias)?)
            }
            _ => None,
        };

        let distinct_sources = if select.distinct && order_by.is_some() {
            items.iter().map(|item| item.resolved.clone()).collect()
        } else {
            Vec::new()
        };

        if (order_by.is_some() || select.having.is_some() || select.qualify.is_some())
            && (select.group_by.is_some() || self.aggregates())
        {
            self.precompute_before_aggregation(&mut items);
        }

        // The columns ahead of the list's own.
        let mut columns = Vec::new();
        if let Some(group_by) = &select.group_by {
            let pipe_aggregate = kind == SelectKind::PipeAggregate;
            columns = self.resolve_group_by(group_by, scope, &items, pipe_aggregate)?;
        } else if kind.is_graph() && self.aggregates() {
            self.group_by_items_of_graph_select(&items)?;
        } else if kind.keeps_input_columns() {
            columns = scope.columns.to_vec();
        }
        for item in &mut items {
            if let SelectItemKind::Expr {
                ast,
                group_by_modifier_calls: Some(_),
                ..
            } = item.kind
            {
                let context = kind.item_context(&item.name, Some(ast));
                self.block.subqueries.resume();
                item.resolved = self.resolve_expr_in(context, ast, scope)?;
                self.block.subqueries.pause();
            }
        }

        let aggregating = self.aggregates();
        let resolve_again = aggregating || self.has_analytic();
        if resolve_again {
            // As in GoogleSQL, the analytic scan computes the calls of the second pass.
            self.reset_analytic();
            // Without a grouping, the second pass also resolves again what the scan below computes.
            let grouping = self.block.aggregation.as_deref().filter(|_| aggregating);
            let computed = grouping.map(|_| &self.block.before_aggregation);
            let computed = computed
                .into_iter()
                .flatten()
                .map(|computed| &computed.expr);
            let retained = grouping.into_iter();
            let retained = retained.flat_map(super::aggregate::Aggregation::retained_expressions);
            let fields = &self.fields_read_from_an_expression;
            let subqueries = &mut self.block.subqueries;
            subqueries.replay(retained.chain(computed), &mut |subquery, variables| {
                grouping.is_none_or(|grouping| subquery.read_grouped(variables, grouping, fields))
            });
        }
        columns.reserve_exact(items.len());
        let mut computed = Vec::with_capacity(items.len());
        for (index, item) in items.iter_mut().enumerate() {
            let expr = if resolve_again {
                let mut context = kind.item_context(&item.name, item.ast());
                if aggregating {
                    context.clause = kind.second_pass_clause();
                    context.stage = Stage::AfterGrouping;
                }
                self.in_context(context, |a| a.second_pass_item(index, item, scope))?
            } else {
                std::mem::replace(
                    &mut item.resolved,
                    r::Expr::literal(r::Value::Null, Type::Int64),
                )
            };
            let force_output_column = force_output_columns && !resolve_again;
            let (named, computation) =
                self.finalize_select_item(item, expr, query_alias, force_output_column);
            columns.push(named);
            computed.extend(computation);
        }
        if aggregating {
            self.aggregate_argument_scope(&items);
        } else {
            self.retain_select_analytics(&columns, &computed);
        }
        self.reject_window_without_surviving_calls(kind)?;
        self.block.subqueries = pre_pass.map_or_else(SelectSubqueries::default, |pre_pass| {
            pre_pass.replay(&columns[columns.len() - items.len()..])
        });
        Ok(SelectOutput {
            items,
            columns,
            computed,
            distinct_sources,
        })
    }

    fn reject_window_without_surviving_calls(&self, kind: SelectKind) -> Result<()> {
        if kind == SelectKind::PipeWindow && !self.has_analytic() {
            return Err(Error::unsupported(
                "pipe WINDOW whose expansions replace every window result",
            ));
        }
        Ok(())
    }

    /// Rejects an item that lacks the call its operator exists for.
    fn reject_missing_call(&self, kind: SelectKind, item: &SelectItem<'_>) -> Result<()> {
        if item.calls_group_by_modifiers() {
            return Ok(());
        }
        match kind.missing_call(self.select_item_calls(item)) {
            Some(message) => Err(invalid!(item.span(), "{message}")),
            None => Ok(()),
        }
    }

    /// Resolves QUALIFY ahead of the select list's second pass, only to learn whether it
    /// aggregates.
    fn qualify_pre_pass(
        &mut self,
        qualify: &ast::Qualify,
        scope: &Scope,
        items: &[SelectItem<'_>],
        query_alias: &str,
    ) -> Result<Box<QualifyPrePass>> {
        let mut aliases: Vec<NamedColumn> = Vec::with_capacity(items.len());
        let mut provisional = Vec::new();
        for (at, item) in items.iter().enumerate() {
            if is_internal_alias(&item.name) {
                continue;
            }
            let name = Arc::clone(&item.name);
            let (column, is_provisional) = match &item.resolved {
                r::Expr::ColumnRef { column, .. } => {
                    (column.clone(), self.column_calls(column).analytic)
                }
                expr => {
                    let (ty, collation) = (expr.ty().clone(), expr.value_collation());
                    let name = Arc::clone(&name);
                    let column = self.new_column_with_collation(query_alias, name, ty, collation);
                    (column, true)
                }
            };
            if is_provisional {
                provisional.push((at, column.id));
            }
            aliases.push(NamedColumn::explicit(name, column));
        }
        let qualify_scope = scope.with_select_aliases(&shared_names(aliases));
        let context = ExprContext {
            clause: "SELECT",
            allows_aggregation: true,
            analytic: AnalyticContext::Allowed,
            ..ExprContext::default()
        };
        let analytic = self.block.analytic.clone();
        let analytic_columns = std::mem::take(&mut self.block.analytic_columns);
        let recording = SelectSubqueries::recording();
        let of_the_list = std::mem::replace(&mut self.block.subqueries, recording);
        self.resolve_expr_in(context, &qualify.expr, &qualify_scope)?;
        let subqueries = std::mem::replace(&mut self.block.subqueries, of_the_list);
        self.block.analytic = analytic;
        self.block.analytic_columns = analytic_columns;
        self.clear_after_qualify_pre_pass();
        Ok(Box::new(QualifyPrePass {
            subqueries,
            provisional,
        }))
    }

    /// Adds the scans of the clauses after the select list, which resolved to `output`.
    fn finish_select(
        &mut self,
        select: &ast::Select,
        order_by: Option<&ast::OrderBy>,
        input: SelectInput<'_>,
        output: SelectOutput<'_>,
    ) -> Result<(r::Scan, SharedNames)> {
        let SelectInput {
            kind, scan, scope, ..
        } = input;
        let SelectOutput {
            items,
            columns,
            computed: mut exprs,
            distinct_sources,
        } = output;
        self.recorded_column_access
            .extend(columns.iter().map(|named| &named.column));
        let mut columns = shared_names(columns);

        let (having, qualify, mut order) = self.resolve_clauses_over_select_list(
            select,
            order_by.filter(|_| !select.distinct),
            kind,
            scope,
            &columns,
        )?;

        let scan = self.finish_aggregation(scan)?;
        let mut scan = wrap_in_project(scan, std::mem::take(&mut self.block.after_aggregation));
        if let Some(predicate) = having {
            scan = self.project_select_columns_without_analytic(scan, &mut exprs);
            scan = wrap_in_filter(scan, predicate);
        }
        if self.has_analytic() {
            scan = self.project_select_columns_without_analytic(scan, &mut exprs);
        }
        scan = self.finish_analytic(scan)?;
        scan = wrap_in_project(scan, std::mem::take(&mut self.block.after_analytic));
        if let Some(predicate) = qualify {
            scan = wrap_in_project(scan, std::mem::take(&mut exprs));
            scan = wrap_in_filter(scan, predicate);
        }

        if select.distinct {
            scan = wrap_in_project(scan, std::mem::take(&mut exprs));
            let (producer, problem) = kind.distinct();
            let (distinct, distinct_columns) =
                self.distinct_aggregate(scan, &columns, producer, problem, &|at| items[at].span())?;
            scan = distinct;
            columns = distinct_columns;
            order = order_by
                .map(|order_by| {
                    let ordinals = kind.ordinals();
                    self.resolve_order_by_after_distinct(
                        order_by,
                        scope,
                        &columns,
                        distinct_sources,
                        ordinals,
                    )
                })
                .transpose()?;
        }

        let column_list = || columns_of(&columns);
        let mut scan = match order {
            Some(plan) => wrap_in_order_by(wrap_in_project(scan, exprs), plan, column_list()),
            None if select.distinct || exprs.is_empty() && kind.keeps_input_scan() => scan,
            None => project_scan(scan, exprs, column_list()),
        };
        if kind == SelectKind::PipeAggregate {
            scan = pipe_aggregate_ordering(select, scan, &columns, &items)?;
        }
        Ok((scan, columns))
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
            allows_aggregation: true,
            stage: self.stage_after_select_list(),
            ..ExprContext::with_inline_windows("ORDER BY clause")
        };
        let plan = self.in_context(context, |a| {
            a.resolve_order_by(order_by, scope, columns, kind.ordinals())
        })?;
        if !aggregating && self.aggregates() {
            reject!(
                order_by.span,
                "The ORDER BY clause only allows aggregation if GROUP BY or SELECT list \
                 aggregation is present"
            );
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
        at: &dyn Fn(usize) -> Span,
    ) -> Result<(r::Scan, SharedNames)> {
        let mut group_by_list: Vec<r::ComputedColumn> = Vec::new();
        let mut remapped = Vec::with_capacity(names.len());
        let mut by_input: HashMap<usize, r::ResolvedColumn> = HashMap::default();

        for (index, named) in names.iter().enumerate() {
            if let Some(description) = types::ungroupable_description(&named.column.ty) {
                let name = if is_internal_alias(&named.name) {
                    &(index + 1).to_string()
                } else {
                    &*named.name
                };
                return Err(Error::type_mismatch(
                    at(index),
                    format!("Column {name} of type {description} {problem}"),
                ));
            }
            let output = by_input.get_or_insert_with(named.column.id, || {
                let read = r::Expr::local_column_ref(named.column.clone());
                let key = self.compute_column(producer, Arc::clone(&named.column.name), read);
                let column = key.column.clone();
                group_by_list.push(key);
                column
            });
            remapped.push(named.with_column(output.clone()));
        }

        let column_list: Vec<_> = group_by_list.iter().map(|key| key.column.clone()).collect();
        self.recorded_column_access.extend(&column_list);
        Ok((
            r::Scan::Aggregate(Box::new(r::AggregateScan {
                hint_list: Vec::new(),
                input: r::Spine::new(input),
                base: r::AggregateBase {
                    group_by_list,
                    aggregate_list: Vec::new(),
                    grouping_set_list: Vec::new(),
                    grouping_call_list: Vec::new(),
                    column_list,
                },
            })),
            shared_names(remapped),
        ))
    }
}
