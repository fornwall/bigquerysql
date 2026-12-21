use super::expr::name::implicit_field_name;
use super::index::{HashIndex, NameIndex};
use super::prune::ColumnIdSet;
use super::scope::CorrelationScope;
use super::types;
use super::{
    AnalyticContext, Analyzer, ExprContext, Findings, LimitOperandClause, Scope, SelectItem,
    SelectItemKind, functions, is_internal_alias,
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

pub use call::is_unregistered_differential_privacy_function;
pub(super) use call::{
    counted_aggregate, differential_privacy_function, differential_privacy_variant,
};
pub(crate) use group_by::reject_struct_group_by_key;
pub(super) use group_key::same_expression_for_group_by;
pub(super) use group_key::same_field_path;
use group_key::{field_path, field_path_root, group_key_hash};
pub(super) use horizontal::HorizontalAggregateInput;
use modifiers::{
    ModifiedAggregate, builtin_modifier_in_arguments, user_defined_modifier_in_arguments,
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

    pub(super) fn of_written(written: &str) -> Option<PrivacyMode> {
        [
            PrivacyMode::DifferentialPrivacy,
            PrivacyMode::AggregationThreshold,
        ]
        .into_iter()
        .find(|mode| written.eq_ignore_case(mode.keyword()))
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AggregationOutput {
    Sql,
    GraphReturn,
    GraphWith,
    Pivot,
}

pub(super) struct Aggregation {
    output: AggregationOutput,
    privacy_mode: Option<PrivacyMode>,
    is_multi_level: bool,
    privacy_options: Vec<r::ResolvedOption>,
    pre_scope: Rc<Scope>,
    group_by_list: Vec<r::ComputedColumn>,
    /// The keys by the hash of their expression and of the one in `group_by_pre_exprs`.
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
    group_by_select_columns: Vec<Option<r::ResolvedColumn>>,
    group_by_pre_exprs: Vec<Option<r::Expr>>,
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

    fn new(
        pre_scope: Rc<Scope>,
        privacy_mode: Option<PrivacyMode>,
        privacy_options: Vec<r::ResolvedOption>,
    ) -> Self {
        Aggregation {
            output: AggregationOutput::Sql,
            privacy_mode,
            is_multi_level: false,
            privacy_options,
            pre_scope,
            group_by_list: Vec::new(),
            group_key_index: HashIndex::default(),
            group_key_ids: ColumnIdSet::default(),
            aggregate_list: Vec::new(),
            aggregate_ids: ColumnIdSet::default(),
            grouping_call_list: Vec::new(),
            grouping_set_list: Vec::new(),
            resolved_calls: FastMap::default(),
            grouped: FastMap::default(),
            grouped_paths: Vec::new(),
            select_list_paths: Vec::new(),
            group_by_select_columns: Vec::new(),
            group_by_pre_exprs: Vec::new(),
            pre_aggregate_list: Vec::new(),
            has_group_by: false,
            has_aggregation: false,
            hints: Vec::new(),
        }
    }

    pub(super) fn aggregates(&self) -> bool {
        self.has_group_by || self.has_aggregation
    }

    fn clear_after_qualify_pre_pass(&mut self) {
        let pre_scope = Rc::clone(&self.pre_scope);
        let privacy_mode = self.privacy_mode;
        let privacy_options = std::mem::take(&mut self.privacy_options);
        let has_aggregation = self.has_aggregation;
        let output = self.output;
        *self = Self::new(pre_scope, privacy_mode, privacy_options);
        self.has_aggregation = has_aggregation;
        self.output = output;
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

    fn written_expression_key(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.group_key(expr, |at| {
            let key = self.group_by_pre_exprs[at]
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
        let at = self
            .group_key_index
            .positions(hash)
            .find(|&at| matches(at))?;
        Some(&self.group_by_list[at].column)
    }

    fn push_group_key(
        &mut self,
        column: r::ResolvedColumn,
        expr: r::Expr,
        pre_expr: Option<r::Expr>,
    ) {
        for expr in [Some(&expr), pre_expr.as_ref()].into_iter().flatten() {
            if let Some(hash) = group_key_hash(expr) {
                self.group_key_index.insert(hash, self.group_by_list.len());
            }
        }
        self.group_key_ids.insert(column.id);
        self.group_by_list.push(r::ComputedColumn { column, expr });
        self.group_by_pre_exprs.push(pre_expr);
    }

    fn select_column_key(&self, index: usize) -> Option<&r::ResolvedColumn> {
        self.group_by_select_columns
            .get(index)
            .and_then(Option::as_ref)
    }

    fn record_select_column_key(&mut self, index: usize, column: r::ResolvedColumn) {
        if self.group_by_select_columns.len() <= index {
            self.group_by_select_columns.resize_with(index + 1, || None);
        }
        self.group_by_select_columns[index] = Some(column);
    }

    fn pre_group_by_expr<'a>(&'a self, expr: &'a r::Expr) -> &'a r::Expr {
        self.precomputed_definition(expr).unwrap_or(expr)
    }

    fn precomputed_definition(&self, expr: &r::Expr) -> Option<&r::Expr> {
        let r::Expr::ColumnRef { column, .. } = expr else {
            return None;
        };
        self.pre_aggregate_list
            .iter()
            .find(|cc| cc.column.id == column.id)
            .map(|cc| &cc.expr)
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
    pub(super) fn privacy_mode(&self) -> Option<PrivacyMode> {
        self.aggregation
            .as_ref()
            .and_then(|aggregation| aggregation.privacy_mode)
    }

    pub(super) fn begin_aggregation(
        &mut self,
        from_scope: &Scope,
        privacy_mode: Option<PrivacyMode>,
        privacy_options: Vec<r::ResolvedOption>,
        output: AggregationOutput,
    ) {
        let mut aggregation =
            Aggregation::new(Rc::new(from_scope.clone()), privacy_mode, privacy_options);
        aggregation.output = output;
        self.aggregation = Some(aggregation);
    }

    fn aggregation_column_producer(&self, default: &'static str) -> &'static str {
        match self
            .aggregation
            .as_ref()
            .map(|aggregation| aggregation.output)
        {
            Some(AggregationOutput::GraphReturn | AggregationOutput::GraphWith) => {
                super::graph::GRAPH_TABLE_PRODUCER
            }
            Some(AggregationOutput::Sql | AggregationOutput::Pivot) | None => default,
        }
    }

    pub(super) fn record_partition_columns_as_grouping_keys(
        &mut self,
        columns: &[r::ResolvedColumn],
        input: &r::Scan,
    ) {
        for column in columns {
            let source = super::column_producing_expr_through_projects(input, column).cloned();
            let aggregation = self
                .aggregation
                .as_mut()
                .expect("only a begun aggregation has grouping keys to record");
            aggregation
                .grouped
                .entry(column.id)
                .or_insert_with(|| column.clone());
            if let Some(source) = source.filter(|source| !reads_correlated_column(source)) {
                aggregation.record_grouped_path(&source, column.clone());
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
        let mut fresh = Aggregation::new(Rc::new(scope.clone()), None, Vec::new());
        fresh.output = output;
        let saved = self.aggregation.replace(fresh);
        let context = ExprContext {
            clause,
            allows_aggregation: true,
            ..ExprContext::default()
        };
        let resolved = self.in_context(context, |a| a.resolve_expr(ast_expr, scope));
        let state = std::mem::replace(&mut self.aggregation, saved)
            .expect("the fresh aggregation was installed above");
        (resolved, state)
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
        let is_direct_single_call = match (&resolved, aggregate_list.as_slice()) {
            (
                r::Expr::ColumnRef {
                    column: reference, ..
                },
                [r::ComputedColumn { column, expr }],
            ) => {
                reference.id == column.id
                    && expr.as_aggregate_call().is_some()
                    && !is_grouping_call(expr)
            }
            _ => false,
        };
        if !is_direct_single_call || !group_by_list.is_empty() || !grouping_call_list.is_empty() {
            return Err(Error::invalid_clause_argument(
                Some(ast_expr.span()),
                "PIVOT expression must be an aggregate function call",
            ));
        }
        let call = aggregate_list
            .pop()
            .expect("the shape check above requires one aggregate")
            .expr;
        if call
            .as_aggregate_call()
            .is_some_and(|call| call.multi_level.is_some())
        {
            return Err(Error::invalid_clause_argument(
                Some(ast_expr.span()),
                "PIVOT expression cannot be a multi-level aggregate function call",
            ));
        }
        if call
            .as_aggregate_call()
            .is_some_and(|call| call.where_expr.is_some())
        {
            return Err(Error::invalid_clause_argument(
                Some(ast_expr.span()),
                "PIVOT expression cannot use aggregate filtering WHERE clause",
            ));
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
            &Scope::empty(),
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

    pub(super) fn clear_after_qualify_pre_pass(&mut self) {
        self.aggregation
            .as_mut()
            .expect("the pre-pass runs only for a SELECT with a FROM clause")
            .clear_after_qualify_pre_pass();
    }
}

fn validate_aggregate_and_analytic_support(
    findings: Findings,
    contains_group_by_modifiers: bool,
    written: &str,
    context: &ExprContext,
    at: Span,
) -> Result<()> {
    if contains_group_by_modifiers && !context.allows_aggregation {
        return Err(Error::invalid_clause(
            Some(at),
            format!(
                "Column {written} contains a GROUP BY modifier, which is not allowed in {}",
                context.error_clause()
            ),
        ));
    }
    let reject = |kind: &str| {
        Err(Error::invalid_clause(
            Some(at),
            format!(
                "Column {written} contains an {kind} function, which is not allowed in {}",
                context.error_clause()
            ),
        ))
    };
    if findings.has_aggregation && !context.allows_aggregation {
        return reject("aggregation");
    }
    if findings.has_analytic && context.analytic == AnalyticContext::Forbidden {
        return reject("analytic");
    }
    Ok(())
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

#[derive(Clone, Copy)]
pub(super) enum DistinctSubject {
    Aggregate,
    AnalyticAggregate,
}

impl DistinctSubject {
    const fn name(self) -> &'static str {
        match self {
            Self::Aggregate => "Aggregate functions",
            Self::AnalyticAggregate => "Analytic aggregate functions",
        }
    }
}

pub(super) fn reject_ungroupable_distinct_argument(
    args: &[r::Expr],
    subject: DistinctSubject,
    span: Span,
) -> Result<()> {
    for arg in args {
        if let Some(description) = types::ungroupable_description(arg.ty()) {
            return Err(Error::type_mismatch(
                Some(span),
                format!(
                    "{} with DISTINCT cannot be used with arguments of type {description}",
                    subject.name()
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn null_handling_modifier(
    written: Option<ast::NullHandling>,
) -> r::NullHandlingModifier {
    match written {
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
