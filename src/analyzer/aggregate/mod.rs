use super::expr::name::implicit_field_name;
use super::index::{HashIndex, NameIndex};
use super::prune::ColumnIdSet;
use super::scope::CorrelationScope;
use super::types;
use super::{
    AnalyticContext, Analyzer, CallKinds, ExprContext, HorizontalAggregationContext,
    LimitOperandClause, Scope, SelectItem, SelectItemKind, functions, is_internal_alias,
};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::starts_with_names;
use crate::ast;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

mod call;
mod group_by;
mod group_key;
mod horizontal;
mod modifiers;
mod multi_level;
mod post_grouping;

pub(super) use call::{
    counted_aggregate, differential_privacy_form, differential_privacy_function,
};
pub(crate) use group_by::reject_struct_group_by_key;
pub(super) use group_key::same_expression_for_group_by;
pub(super) use group_key::same_field_path;
use group_key::{field_path, field_path_root, group_key_hash};
pub(super) use horizontal::HorizontalAggregateInput;
use modifiers::{
    ModifiedAggregate, builtin_modifier_in_arguments, grouping_or_filter_modifier,
    user_defined_modifier_in_arguments,
};

pub(super) const GROUP_BY_PRODUCER: &str = "$groupby";

const AGGREGATE_PRODUCER: &str = "$aggregate";

const PRE_GROUP_BY_PRODUCER: &str = "$pre_groupby";

const GROUPING_NEEDS_A_GROUP_BY_KEY: &str =
    "GROUPING must have an argument that exists within the group-by expression list.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PrivacyMode {
    DifferentialPrivacy,
    AggregationThreshold,
}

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

pub(super) struct EnclosingQuery {
    pub(super) scope: Rc<CorrelationScope>,
    pub(super) aggregation: Option<Aggregation>,
    pub(super) post_group_by: bool,
}

impl EnclosingQuery {
    /// The query's aggregation, for a subquery after its GROUP BY.
    pub(super) fn grouping(&self) -> Option<&Aggregation> {
        self.aggregation.as_ref().filter(|_| self.post_group_by)
    }
}

pub(super) struct AggregateFunctionBody {
    pub(super) aggregate_expression_list: Vec<r::ComputedColumn>,
    pub(super) has_a_pre_aggregate_column: bool,
    pub(super) has_grouping_call: bool,
    pub(super) expr: r::Expr,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum AggregationOutput {
    #[default]
    Sql,
    GraphReturn,
    GraphWith,
    Pivot,
}

#[derive(Default)]
pub(super) struct Aggregation {
    output: AggregationOutput,
    privacy_mode: Option<PrivacyMode>,
    is_multi_level: bool,
    privacy_options: Vec<r::ResolvedOption>,
    /// What aggregate arguments resolve in.
    pre_scope: Scope,
    group_by_list: Vec<r::ComputedColumn>,
    /// The keys by the hash of their expression and of their definition.
    group_key_index: HashIndex,
    group_key_ids: ColumnIdSet,
    aggregate_list: Vec<r::ComputedColumn>,
    /// The columns of `aggregate_list` and `grouping_call_list`.
    aggregate_ids: ColumnIdSet,
    grouping_call_list: Vec<r::GroupingCall>,
    grouping_set_list: Vec<r::GroupingSet>,
    resolved_calls: FastMap<Span, r::ResolvedColumn>,
    grouped: FastMap<usize, r::ResolvedColumn>,
    grouped_paths: Vec<(usize, Vec<String>, r::ResolvedColumn)>,
    select_list_paths: Vec<(usize, Vec<String>, r::ResolvedColumn)>,
    /// The keys that are select list items, by the index of the item.
    select_item_keys: FastMap<usize, r::ResolvedColumn>,
    /// What each key that reads a precomputed column stands for.
    key_definitions: Vec<Option<r::Expr>>,
    /// The columns computed before aggregation, whose ids ascend.
    pre_aggregate_list: Vec<r::ComputedColumn>,
    has_group_by: bool,
    has_aggregation: bool,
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

    fn reads_aggregate(&self, expr: &r::Expr) -> bool {
        reads_column(expr, &|id| self.aggregate_ids.contains(&id))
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
            let key = self.key_definitions[at]
                .as_ref()
                .unwrap_or(&self.group_by_list[at].expr);
            same_expression_for_group_by(key, expr)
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

    fn push_group_key(
        &mut self,
        column: r::ResolvedColumn,
        expr: r::Expr,
        definition: Option<r::Expr>,
    ) {
        self.record_grouped_path(&expr, column.clone());
        for expr in [Some(&expr), definition.as_ref()].into_iter().flatten() {
            if let Some(hash) = group_key_hash(expr) {
                self.group_key_index.insert(hash, self.group_by_list.len());
            }
        }
        self.group_key_ids.insert(column.id);
        self.group_by_list.push(r::ComputedColumn { column, expr });
        self.key_definitions.push(definition);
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
        self.group_key_ids.contains(&id) || self.aggregate_ids.contains(&id)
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
        let (base, names) = self.rebase_through_select_list(base.id, names);
        if names.is_empty() {
            self.grouped.entry(base).or_insert(column);
        } else if !self
            .grouped_paths
            .iter()
            .any(|(seen, path, _)| *seen == base && *path == names)
        {
            self.grouped_paths.push((base, names, column));
        }
    }

    fn rebase_through_select_list(&self, base: usize, names: Vec<String>) -> (usize, Vec<String>) {
        let Some((source, prefix, _)) = self
            .select_list_paths
            .iter()
            .find(|(_, _, target)| target.id == base)
        else {
            return (base, names);
        };
        let mut merged = prefix.clone();
        merged.extend(names);
        (*source, merged)
    }

    /// Where the aggregate call that computes `column` was written.
    fn call_span(&self, column: &r::ResolvedColumn) -> Option<Span> {
        let mut calls = self.resolved_calls.iter();
        calls.find_map(|(span, resolved)| (resolved.id == column.id).then_some(*span))
    }

    fn into_scan(mut self, input: r::Scan) -> Result<r::Scan> {
        let mut aggregates = self.aggregate_list.iter();
        if let Some(grouping) = aggregates.find(|computed| is_grouping_call(&computed.expr)) {
            return Err(Error::invalid_clause_argument(
                self.call_span(&grouping.column),
                GROUPING_NEEDS_A_GROUP_BY_KEY,
            ));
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
                input: r::ScanSpine::new(input),
                base,
            })),
            Some(PrivacyMode::DifferentialPrivacy) => r::Scan::DifferentialPrivacyAggregate(
                Box::new(r::DifferentialPrivacyAggregateScan {
                    hint_list,
                    input: Box::new(input),
                    base,
                    option_list: self.privacy_options,
                }),
            ),
            Some(PrivacyMode::AggregationThreshold) => r::Scan::AggregationThresholdAggregate(
                Box::new(r::AggregationThresholdAggregateScan {
                    hint_list,
                    input: Box::new(input),
                    base,
                    option_list: self.privacy_options,
                }),
            ),
        })
    }
}

impl Analyzer<'_> {
    /// The state of the aggregation being resolved, for callers that only run within one.
    fn aggregation(&self) -> &Aggregation {
        self.aggregation.as_ref().expect("an open aggregation")
    }

    fn aggregation_mut(&mut self) -> &mut Aggregation {
        self.aggregation.as_mut().expect("an open aggregation")
    }

    pub(super) fn privacy_mode(&self) -> Option<PrivacyMode> {
        self.aggregation
            .as_ref()
            .and_then(|aggregation| aggregation.privacy_mode)
    }

    fn aggregates_into(&self, output: AggregationOutput) -> bool {
        let aggregation = self.aggregation.as_ref();
        aggregation.is_some_and(|aggregation| aggregation.output == output)
    }

    pub(super) fn begin_aggregation(
        &mut self,
        from_scope: &Scope,
        privacy_mode: Option<PrivacyMode>,
        privacy_options: Vec<r::ResolvedOption>,
        output: AggregationOutput,
    ) {
        self.aggregation = Some(Aggregation {
            output,
            privacy_mode,
            privacy_options,
            pre_scope: from_scope.clone(),
            ..Aggregation::default()
        });
    }

    fn aggregation_column_producer(&self, default: &'static str) -> &'static str {
        if self.aggregates_into(AggregationOutput::GraphReturn)
            || self.aggregates_into(AggregationOutput::GraphWith)
        {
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
        definition: Option<r::Expr>,
    ) -> r::ResolvedColumn {
        let column = self.new_column_for_expr(producer, name, &key);
        self.aggregation_mut()
            .push_group_key(column.clone(), key, definition);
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
                .entry(column.id)
                .or_insert_with(|| column.clone());
            let source = super::column_producing_expr_through_projects(input, column);
            if let Some(source) = source.filter(|source| !reads_correlated_column(source)) {
                aggregation.record_grouped_path(source, column.clone());
            }
        }
    }

    pub(super) fn aggregates(&self) -> bool {
        self.aggregation
            .as_ref()
            .is_some_and(Aggregation::aggregates)
    }

    fn has_grouping_call(&self) -> bool {
        self.aggregation
            .as_ref()
            .is_some_and(|agg| !agg.grouping_call_list.is_empty())
    }

    fn already_hoisted_call(&self, span: Span) -> Option<r::Expr> {
        let column = self.aggregation.as_ref()?.resolved_calls.get(&span)?;
        Some(r::Expr::local_column_ref(column.clone()))
    }

    pub(super) fn pending_aggregate_spans(&self) -> Vec<Span> {
        let Some(aggregation) = &self.aggregation else {
            return Vec::new();
        };
        aggregation
            .aggregate_list
            .iter()
            .filter_map(|computed| aggregation.call_span(&computed.column))
            .collect()
    }

    pub(super) fn mark_deferred_aggregation(&mut self) {
        if let Some(agg) = self.aggregation.as_mut() {
            agg.has_aggregation = true;
        }
    }

    pub(super) fn finish_aggregation(&mut self, input: r::Scan) -> Result<r::Scan> {
        match self.aggregation.take() {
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

    fn resolve_in_fresh_aggregation(
        &mut self,
        clause: &'static str,
        output: AggregationOutput,
        ast_expr: &ast::Expr,
        scope: &Scope,
    ) -> (Result<r::Expr>, Aggregation) {
        let saved = self.aggregation.replace(Aggregation {
            output,
            pre_scope: scope.clone(),
            ..Aggregation::default()
        });
        let context = ExprContext {
            allows_aggregation: true,
            ..ExprContext::clause(clause)
        };
        let resolved = self.in_context(context, |a| a.resolve_expr(ast_expr, scope));
        let state = std::mem::replace(&mut self.aggregation, saved);
        (resolved, state.expect("the fresh aggregation"))
    }

    pub(super) fn resolve_pivot_aggregate(
        &mut self,
        ast_expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<(r::Expr, Vec<r::ComputedColumn>)> {
        let (resolved, pivot_state) =
            self.resolve_in_fresh_aggregation("PIVOT", AggregationOutput::Pivot, ast_expr, scope);
        let resolved = resolved?;

        let Aggregation {
            mut aggregate_list,
            pre_aggregate_list,
            grouping_call_list,
            group_by_list,
            ..
        } = pivot_state;
        let invalid = |message| {
            Err(Error::invalid_clause_argument(
                Some(ast_expr.span()),
                message,
            ))
        };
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
        let (resolved, state) = self.resolve_in_fresh_aggregation(
            clause,
            AggregationOutput::Sql,
            ast_expr,
            &Scope::default(),
        );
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
            output: aggregation.output,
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
    Err(Error::invalid_clause(
        Some(at),
        format!(
            "Column {name} contains {contents}, which is not allowed in {}",
            context.error_clause()
        ),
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
        r::Expr::MakeProto { fields, .. } => fields.iter().any(|field| test(&field.expr)),
        r::Expr::Cast { expr, format, .. } => {
            test(expr)
                || format.as_deref().is_some_and(|format| {
                    test(&format.format) || format.time_zone.as_ref().is_some_and(test)
                })
        }
        r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => test(expr),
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

fn reads_column(expr: &r::Expr, produced: &dyn Fn(usize) -> bool) -> bool {
    match expr {
        r::Expr::ColumnRef { column, .. } => produced(column.id),
        _ => any_operand(expr, &mut |operand| reads_column(operand, produced)),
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
                Some(span),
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
