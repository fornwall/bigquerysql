use super::expr::name::implicit_field_name;
use super::index::Names;
use super::prune::ColumnIdSet;
use super::types;
use super::{
    AnalyticContext, Analyzer, CallKinds, EnclosingQuery, ExprContext,
    HorizontalAggregationContext, Scope, SelectItem, SelectItemKind, Stage, functions,
    is_internal_alias,
};
use crate::ascii::AsciiCase as _;
use crate::ascii::starts_with_names;
use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::hash::{HashIndex, HashMap};
use crate::resolved as r;
pub(super) use crate::resolved::PrivacyMode;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

mod call;
mod group_by;
mod group_key;
mod horizontal;
mod measure;
mod modifiers;
mod multi_level;
mod post_grouping;

pub(super) use call::{
    ModifiedAggregate, counted_aggregate, differential_privacy_form, differential_privacy_function,
};
use group_key::field_path;
pub(crate) use group_key::field_path_root;
pub(super) use group_key::{group_key_hash, same_expression_for_group_by, same_field_path};
pub(super) use horizontal::HorizontalAggregateInput;
pub(super) use measure::{aggregate_measures, measured_field};
use modifiers::grouping_or_filter_modifier;

pub(super) const GROUP_BY_PRODUCER: &str = "$groupby";

const AGGREGATE_PRODUCER: &str = "$aggregate";

const PRE_GROUP_BY_PRODUCER: &str = "$pre_groupby";

const GROUPING_NEEDS_A_GROUP_BY_KEY: &str =
    "GROUPING must have an argument that exists within the group-by expression list.";

impl PrivacyMode {
    pub(super) fn sentence_label(self) -> &'static str {
        match self {
            PrivacyMode::DifferentialPrivacy => "Differential privacy",
            PrivacyMode::AggregationThreshold => "Aggregation threshold",
        }
    }

    pub(super) fn option_clause(self) -> &'static str {
        match self {
            PrivacyMode::DifferentialPrivacy => "differential privacy option",
            PrivacyMode::AggregationThreshold => "aggregation threshold option",
        }
    }

    pub(super) fn keyword(self) -> &'static str {
        match self {
            PrivacyMode::DifferentialPrivacy => "DIFFERENTIAL_PRIVACY",
            PrivacyMode::AggregationThreshold => "AGGREGATION_THRESHOLD",
        }
    }

    pub(super) fn of_keyword(keyword: &str) -> Option<PrivacyMode> {
        [
            PrivacyMode::DifferentialPrivacy,
            PrivacyMode::AggregationThreshold,
        ]
        .into_iter()
        .find(|mode| keyword.eq_ignore_case(mode.keyword()))
    }
}

pub(super) struct AggregateFunctionBody {
    pub(super) aggregate_expression_list: Vec<r::ComputedColumn>,
    pub(super) has_a_pre_aggregate_column: bool,
    pub(super) has_grouping_call: bool,
    pub(super) expr: r::Expr,
}

#[derive(Default)]
pub(super) struct Aggregation {
    /// The name of the GQL operator that aggregates, if one does.
    graph_operator: Option<&'static str>,
    privacy_mode: Option<PrivacyMode>,
    is_multi_level: bool,
    privacy_options: Vec<r::ResolvedOption>,
    /// What aggregate arguments resolve in.
    pre_scope: Scope,
    group_by_list: Vec<r::ComputedColumn>,
    /// The keys by the hash of their expression and of their definition.
    group_key_index: HashIndex,
    aggregate_list: Vec<r::ComputedColumn>,
    grouping_call_list: Vec<r::GroupingCall>,
    grouping_set_list: Vec<r::GroupingSet>,
    /// The columns of the three lists: keys, aggregates and GROUPING calls.
    column_ids: ColumnIdSet,
    resolved_calls: HashMap<Span, r::ResolvedColumn>,
    grouped: HashMap<usize, r::ResolvedColumn>,
    grouped_paths: Vec<(usize, Vec<String>, r::ResolvedColumn)>,
    /// The keys that are select list items, by the index of the item.
    select_item_keys: HashMap<usize, r::ResolvedColumn>,
    /// The columns computed before aggregation, whose ids ascend.
    pre_aggregate_list: Vec<r::ComputedColumn>,
    has_group_by: bool,
    has_aggregation: bool,
    /// The rows that the aggregate being resolved in `MEASURES` ranges over, those of a pattern
    /// variable or all, once a column settles it.
    pub(super) row_range: Option<Option<String>>,
    /// The pattern variables that aggregates of `MEASURES` range over, by the id of their column.
    pub(super) pattern_variables: Vec<(usize, String)>,
    hints: Vec<r::ResolvedOption>,
}

impl Aggregation {
    pub(super) fn retained_expressions(&self) -> impl Iterator<Item = &r::Expr> {
        self.group_by_list
            .iter()
            .chain(&self.aggregate_list)
            .chain(&self.pre_aggregate_list)
            .map(|computed| &computed.expr)
    }

    pub(super) fn aggregates(&self) -> bool {
        self.has_group_by || self.has_aggregation
    }

    fn field_path_key(&self, key: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.group_key(key, |at| same_field_path(&self.group_by_list[at].expr, key))
    }

    fn expression_key(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.group_key(expr, |at| {
            same_expression_for_group_by(&self.group_by_list[at].expr, expr)
        })
    }

    /// The key whose definition, or else expression, `expr` repeats.
    fn definition_key(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.group_key(expr, |at| {
            let key = &self.group_by_list[at].expr;
            same_expression_for_group_by(self.precomputed_definition(key).unwrap_or(key), expr)
        })
    }

    /// The first group key that `matches`, of those that hash like `expr`.
    fn group_key(
        &self,
        expr: &r::Expr,
        matches: impl Fn(usize) -> bool,
    ) -> Option<&r::ResolvedColumn> {
        let hash = group_key_hash(expr)?;
        let mut candidates = self.group_key_index.positions(hash);
        let at = candidates.find(|&at| matches(at))?;
        Some(&self.group_by_list[at].column)
    }

    fn push_group_key(&mut self, key: r::ComputedColumn) {
        let definition = self.precomputed_definition(&key.expr).cloned();
        for expr in [Some(&key.expr), definition.as_ref()].into_iter().flatten() {
            self.record_grouped_path(expr, key.column.clone());
            if let Some(hash) = group_key_hash(expr) {
                self.group_key_index.insert(hash, self.group_by_list.len());
            }
        }
        self.column_ids.insert(key.column.id);
        self.group_by_list.push(key);
    }

    fn precomputed(&self, id: usize) -> Option<&r::ComputedColumn> {
        let columns = &self.pre_aggregate_list;
        let at = columns.binary_search_by_key(&id, |computed| computed.column.id);
        at.ok().map(|at| &columns[at])
    }

    /// What `expr` stands for if it reads a precomputed column.
    fn precomputed_definition(&self, expr: &r::Expr) -> Option<&r::Expr> {
        let r::Expr::ColumnRef { column, .. } = expr else {
            return None;
        };
        self.precomputed(column.id).map(|computed| &computed.expr)
    }

    /// The precomputed column that `expr` repeats the definition of.
    fn precomputed_column_of(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        let mut columns = self.pre_aggregate_list.iter();
        columns
            .find(|computed| same_expression_for_group_by(expr, &computed.expr))
            .map(|computed| &computed.column)
    }

    pub(super) fn produces(&self, id: usize) -> bool {
        self.column_ids.contains(id)
    }

    /// The grouping key that takes the place of the column `id`.
    pub(super) fn grouped_column(&self, id: usize) -> Option<&r::ResolvedColumn> {
        self.grouped.get(&id)
    }

    /// Whether a field of the column `id` is a grouping key.
    pub(super) fn groups_by_field_of(&self, id: usize) -> bool {
        self.grouped_paths.iter().any(|(base, ..)| *base == id)
    }

    /// The grouping key that takes the place of `expr`, a field of a column.
    pub(super) fn grouped_field(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        let (column, names) = field_path(expr)?;
        let mut paths = self.grouped_paths.iter();
        let (.., key) = paths.find(|(base, path, _)| *base == column.id && *path == names)?;
        Some(key)
    }

    fn grouped_path_prefix(
        &self,
        id: usize,
        names: &[ast::Identifier],
    ) -> Option<(&r::ResolvedColumn, usize)> {
        self.grouped_paths
            .iter()
            .filter(|(base, path, _)| {
                *base == id && starts_with_names(names.iter().map(ast::Identifier::as_str), path)
            })
            .max_by_key(|(_, path, _)| path.len())
            .map(|(_, path, post)| (post, path.len()))
    }

    fn record_grouped_path(&mut self, key: &r::Expr, column: r::ResolvedColumn) {
        let Some((base, names)) = field_path(key) else {
            return;
        };
        let base = base.id;
        if names.is_empty() {
            self.grouped.get_or_insert_with(base, || column);
        } else if !self
            .grouped_paths
            .iter()
            .any(|(seen, path, _)| *seen == base && *path == names)
        {
            self.grouped_paths.push((base, names, column));
        }
    }

    /// Where the aggregate call that computes `column` was written.
    fn call_span(&self, column: &r::ResolvedColumn) -> Option<Span> {
        let mut calls = self.resolved_calls.iter();
        calls.find_map(|(span, resolved)| (resolved.id == column.id).then_some(*span))
    }

    fn into_scan(mut self, input: r::Scan) -> Result<r::Scan> {
        let mut aggregates = self.aggregate_list.iter();
        if let Some(grouping) = aggregates.find(|computed| is_grouping_call(&computed.expr)) {
            reject!(
                self.call_span(&grouping.column),
                "{GROUPING_NEEDS_A_GROUP_BY_KEY}"
            );
        }
        let hint_list = std::mem::take(&mut self.hints);
        let input = super::wrap_in_project(input, self.pre_aggregate_list);
        let column_list = self
            .group_by_list
            .iter()
            .chain(&self.aggregate_list)
            .map(|cc| cc.column.clone())
            .chain(
                self.grouping_call_list
                    .iter()
                    .map(|call| call.output_column.clone()),
            )
            .collect();
        let base = r::AggregateBase {
            group_by_list: self.group_by_list,
            aggregate_list: self.aggregate_list,
            grouping_set_list: self.grouping_set_list,
            grouping_call_list: self.grouping_call_list,
            column_list,
        };
        Ok(match self.privacy_mode {
            None => r::Scan::Aggregate(Box::new(r::AggregateScan {
                hint_list,
                input: r::Spine::new(input),
                base,
            })),
            Some(mode) => r::Scan::PrivacyAggregate(Box::new(r::PrivacyAggregateScan {
                mode,
                hint_list,
                input: Box::new(input),
                base,
                option_list: self.privacy_options,
            })),
        })
    }
}

impl Analyzer<'_> {
    /// The state of the aggregation being resolved, for callers that only run within one.
    fn aggregation(&self) -> &Aggregation {
        self.block
            .aggregation
            .as_ref()
            .expect("an open aggregation")
    }

    pub(super) fn aggregation_mut(&mut self) -> &mut Aggregation {
        self.block
            .aggregation
            .as_mut()
            .expect("an open aggregation")
    }

    pub(super) fn privacy_mode(&self) -> Option<PrivacyMode> {
        self.block
            .aggregation
            .as_ref()
            .and_then(|aggregation| aggregation.privacy_mode)
    }

    /// The name of the GQL operator that aggregates, if one does.
    fn aggregating_graph_operator(&self) -> Option<&'static str> {
        self.block.aggregation.as_ref()?.graph_operator
    }

    pub(super) fn begin_aggregation(
        &mut self,
        from_scope: &Scope,
        privacy_mode: Option<PrivacyMode>,
        privacy_options: Vec<r::ResolvedOption>,
        graph_operator: Option<&'static str>,
    ) {
        self.block.aggregation = Some(Box::new(Aggregation {
            graph_operator,
            privacy_mode,
            privacy_options,
            pre_scope: from_scope.clone(),
            ..Aggregation::default()
        }));
    }

    fn aggregation_column_producer(&self, default: &'static str) -> &'static str {
        if self.aggregating_graph_operator().is_some() {
            super::graph::GRAPH_TABLE_PRODUCER
        } else {
            default
        }
    }

    /// Groups by `key` under a new column.
    fn add_group_key(
        &mut self,
        producer: &'static str,
        name: Arc<str>,
        key: r::Expr,
    ) -> r::ResolvedColumn {
        let key = self.compute_column(producer, name, key);
        let column = key.column.clone();
        self.aggregation_mut().push_group_key(key);
        column
    }

    pub(super) fn record_partition_columns_as_grouping_keys(
        &mut self,
        columns: &[r::ResolvedColumn],
        input: &r::Scan,
    ) {
        let aggregation = self.aggregation_mut();
        for column in columns {
            aggregation
                .grouped
                .get_or_insert_with(column.id, || column.clone());
            let source = super::column_producing_expr_through_projects(input, column);
            if let Some(source) = source.filter(|source| !reads_correlated_column(source)) {
                aggregation.record_grouped_path(source, column.clone());
            }
        }
    }

    pub(super) fn aggregates(&self) -> bool {
        self.block
            .aggregation
            .as_ref()
            .is_some_and(|aggregation| aggregation.aggregates())
    }

    /// The stage of the clauses that are computed after the select list.
    pub(super) fn stage_after_select_list(&self) -> Stage {
        if self.aggregates() {
            Stage::AfterGrouping
        } else {
            Stage::BeforeGrouping
        }
    }

    fn has_grouping_call(&self) -> bool {
        self.block
            .aggregation
            .as_ref()
            .is_some_and(|agg| !agg.grouping_call_list.is_empty())
    }

    fn already_hoisted_call(&self, span: Span) -> Option<r::Expr> {
        let column = self.block.aggregation.as_ref()?.resolved_calls.get(&span)?;
        Some(r::Expr::local_column_ref(column.clone()))
    }

    pub(super) fn mark_deferred_aggregation(&mut self) {
        if let Some(agg) = self.block.aggregation.as_mut() {
            agg.has_aggregation = true;
        }
    }

    pub(super) fn finish_aggregation(&mut self, input: r::Scan) -> Result<r::Scan> {
        match self.block.aggregation.take() {
            Some(agg) if agg.aggregates() => agg.into_scan(input),
            Some(agg) => {
                debug_assert!(
                    agg.pre_aggregate_list.is_empty(),
                    "a non-aggregating query cannot drop pre-aggregation computed columns"
                );
                Ok(input)
            }
            None => Ok(input),
        }
    }

    /// Calls `resolve` with an aggregation of its own over the rows of `scope`, and returns that
    /// too.
    fn in_own_aggregation(
        &mut self,
        context: ExprContext,
        scope: &Scope,
        resolve: impl FnOnce(&mut Self) -> Result<r::Expr>,
    ) -> (Result<r::Expr>, Aggregation) {
        let saved = self.block.aggregation.replace(Box::new(Aggregation {
            pre_scope: scope.clone(),
            ..Aggregation::default()
        }));
        let context = ExprContext {
            allows_aggregation: true,
            ..context
        };
        let resolved = self.in_context(context, resolve);
        let own = std::mem::replace(&mut self.block.aggregation, saved);
        (resolved, *own.expect("the aggregation set above"))
    }

    pub(super) fn resolve_pivot_aggregate(
        &mut self,
        ast_expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<(r::Expr, Vec<r::ComputedColumn>)> {
        let (resolved, pivot_state) = self.in_own_aggregation("PIVOT".into(), scope, |analyzer| {
            analyzer.resolve_expr(ast_expr, scope)
        });
        let resolved = resolved?;

        let Aggregation {
            mut aggregate_list,
            pre_aggregate_list,
            grouping_call_list,
            group_by_list,
            ..
        } = pivot_state;
        let invalid = |message| Err(invalid!(ast_expr.span(), "{message}"));
        let call = match (resolved, aggregate_list.pop()) {
            (r::Expr::ColumnRef { column, .. }, Some(computed))
                if column.id == computed.column.id
                    && aggregate_list.is_empty()
                    && group_by_list.is_empty()
                    && grouping_call_list.is_empty()
                    && !is_grouping_call(&computed.expr) =>
            {
                computed.expr
            }
            _ => return invalid("PIVOT expression must be an aggregate function call"),
        };
        if let Some(aggregate) = call.as_aggregate_call() {
            if aggregate.function == Function::Builtin(BuiltinFunction::Agg) {
                return invalid("PIVOT expression cannot be a measure type AGG function call");
            }
            if aggregate.multi_level.is_some() {
                return invalid("PIVOT expression cannot be a multi-level aggregate function call");
            }
            if aggregate.where_expr.is_some() {
                return invalid("PIVOT expression cannot use aggregate filtering WHERE clause");
            }
        }
        Ok((call, pre_aggregate_list))
    }

    pub(super) fn resolve_aggregate_function_body(
        &mut self,
        clause: &'static str,
        ast_expr: &ast::Expr,
    ) -> Result<AggregateFunctionBody> {
        let scope = &Scope::default();
        let (resolved, state) = self.in_own_aggregation(clause.into(), scope, |analyzer| {
            analyzer.resolve_expr(ast_expr, scope)
        });
        let expr = resolved?;

        let Aggregation {
            aggregate_list,
            pre_aggregate_list,
            grouping_call_list,
            group_by_list,
            ..
        } = state;
        debug_assert!(
            group_by_list.is_empty(),
            "a function body has no GROUP BY clause to fill grouping keys from"
        );
        let has_grouping_call = !grouping_call_list.is_empty()
            || aggregate_list
                .iter()
                .any(|computed| is_grouping_call(&computed.expr));
        Ok(AggregateFunctionBody {
            aggregate_expression_list: aggregate_list,
            has_a_pre_aggregate_column: !pre_aggregate_list.is_empty(),
            has_grouping_call,
            expr,
        })
    }

    /// Forgets what the pre-pass over QUALIFY resolved, except that the query aggregates.
    pub(super) fn clear_after_qualify_pre_pass(&mut self) {
        let aggregation = self.aggregation_mut();
        *aggregation = Aggregation {
            graph_operator: aggregation.graph_operator,
            privacy_mode: aggregation.privacy_mode,
            privacy_options: std::mem::take(&mut aggregation.privacy_options),
            pre_scope: aggregation.pre_scope.clone(),
            has_aggregation: aggregation.has_aggregation,
            ..Aggregation::default()
        };
    }
}

fn validate_aggregate_and_analytic_support(
    calls: CallKinds,
    contains_group_by_modifiers: bool,
    name: &str,
    context: &ExprContext,
    at: Span,
) -> Result<()> {
    let contents = if context.allows_aggregation {
        None
    } else if contains_group_by_modifiers {
        Some("a GROUP BY modifier")
    } else if calls.aggregate {
        Some("an aggregation function")
    } else {
        None
    };
    let forbids_analytic = context.analytic == AnalyticContext::Forbidden;
    let analytic = (calls.analytic && forbids_analytic).then_some("an analytic function");
    let Some(contents) = contents.or(analytic) else {
        return Ok(());
    };
    Err(invalid!(
        at,
        "Column {name} contains {contents}, which is not allowed in {}",
        context.error_clause()
    ))
}

fn reads_correlated_column(expr: &r::Expr) -> bool {
    use crate::resolved::visit::{Node, Visitable as _};
    expr.descendants().any(|node| {
        matches!(
            node,
            Node::Expr(r::Expr::ColumnRef {
                is_correlated: true,
                ..
            })
        )
    })
}

/// Whether an operand of `expr` passes `test`: a direct subexpression, not counting an
/// aggregate call's modifiers or a subquery's query.
fn any_operand(expr: &r::Expr, test: &mut dyn FnMut(&r::Expr) -> bool) -> bool {
    match expr {
        r::Expr::FunctionCall { args, .. } | r::Expr::MakeStruct { fields: args, .. } => {
            args.iter().any(test)
        }
        r::Expr::AggregateFunctionCall(call) => call.args.iter().any(test),
        r::Expr::AnalyticFunctionCall(call) => call.args.iter().any(test),
        r::Expr::ArrayAggregate(array) => {
            test(&array.array)
                || array
                    .pre_aggregate_computed_column_list
                    .iter()
                    .any(|computed| test(&computed.expr))
                || test(&array.aggregate)
        }
        r::Expr::Cast { expr, format, .. } => {
            test(expr)
                || format.as_deref().is_some_and(|format| {
                    test(&format.format) || format.time_zone.as_ref().is_some_and(test)
                })
        }
        r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => test(expr),
        r::Expr::GraphGetElementProperty(property) => test(&property.expr),
        r::Expr::WithExpr(with) => {
            with.assignment_list
                .iter()
                .any(|assignment| test(&assignment.expr))
                || test(&with.expr)
        }
        r::Expr::SubqueryExpr(subquery) => subquery.in_expr.as_deref().is_some_and(test),
        r::Expr::ColumnRef { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::Literal { .. }
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. } => false,
    }
}

pub(super) fn reject_ungroupable_distinct_argument(
    args: &[r::Expr],
    functions: &str,
    span: Span,
) -> Result<()> {
    for arg in args {
        if let Some(description) = types::ungroupable_description(arg.ty()) {
            return Err(Error::type_mismatch(
                span,
                format!(
                    "{functions} with DISTINCT cannot be used with arguments of type {description}"
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn null_handling_modifier(
    modifier: Option<ast::NullHandling>,
) -> r::NullHandlingModifier {
    match modifier {
        None => r::NullHandlingModifier::DefaultNullHandling,
        Some(ast::NullHandling::Ignore) => r::NullHandlingModifier::IgnoreNulls,
        Some(ast::NullHandling::Respect) => r::NullHandlingModifier::RespectNulls,
    }
}

fn is_grouping_call(expr: &r::Expr) -> bool {
    matches!(
        expr.as_aggregate_call().map(|call| &call.function),
        Some(Function::Builtin(BuiltinFunction::Grouping))
    )
}
