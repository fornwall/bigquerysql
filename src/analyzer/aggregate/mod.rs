use super::expr::name::implicit_field_name;
use super::prune::ColumnIdSet;
use super::scope::CorrelationScope;
use super::scope::case_insensitive_fingerprint;
use super::types;
use super::{
    AnalyticContext, Analyzer, ExprContext, LimitOperandClause, Scope, SelectItem, functions,
    is_internal_alias,
};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::starts_with_names;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::types::Type;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

mod call;
mod group_by;
mod group_key;
mod horizontal;
mod modifiers;
mod multi_level;
mod post_grouping;

use super::bucket::Bucket;
pub use call::is_unregistered_differential_privacy_function;
pub(super) use call::{
    counted_aggregate, differential_privacy_function, differential_privacy_variant,
};
use group_by::SelectAliases;
pub(crate) use group_by::reject_struct_group_by_key;
pub(super) use group_key::same_expression_for_group_by;
pub(super) use group_key::same_field_path;
use group_key::{
    FieldPathStep, field_path, field_path_fingerprint, field_path_step,
    grouping_expression_fingerprint, insert_hash_index,
};
pub(super) use horizontal::HorizontalAggregateInput;
use modifiers::{
    ModifiedAggregate, builtin_modifier_in_arguments, user_defined_modifier_in_arguments,
};

const GROUP_BY_PRODUCER: &str = "$groupby";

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
    post_grouping_outputs: ColumnIdSet,
}

impl EnclosingQuery {
    pub(super) fn new(
        scope: Rc<CorrelationScope>,
        aggregation: Option<Aggregation>,
        post_group_by: bool,
    ) -> Self {
        let post_grouping_outputs = aggregation
            .as_ref()
            .filter(|_| post_group_by)
            .into_iter()
            .flat_map(|agg| agg.group_by_list.iter().chain(&agg.aggregate_list))
            .map(|column| column.column.id)
            .collect();
        Self {
            scope,
            aggregation,
            post_group_by,
            post_grouping_outputs,
        }
    }

    pub(super) fn post_grouping_output_holds(&self, column: &r::ResolvedColumn) -> bool {
        self.post_grouping_outputs.contains(&column.id)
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
    group_by_field_paths: HashMap<u64, Bucket<usize>>,
    group_by_expressions: HashMap<u64, Bucket<usize>>,
    group_by_written_expressions: HashMap<u64, Bucket<usize>>,
    aggregate_list: Vec<r::ComputedColumn>,
    grouping_call_list: Vec<r::GroupingCall>,
    grouping_set_list: Vec<r::GroupingSet>,
    resolved_calls: Vec<(Span, r::ResolvedColumn)>,
    grouped: Vec<(usize, r::ResolvedColumn)>,
    grouped_paths: Vec<(usize, Vec<String>, r::ResolvedColumn)>,
    select_list_paths: Vec<(usize, Vec<String>, r::ResolvedColumn)>,
    group_by_select_columns: Vec<Option<r::ResolvedColumn>>,
    group_by_pre_exprs: Vec<Option<r::Expr>>,
    pre_aggregate_list: Vec<r::ComputedColumn>,
    pre_group_by_columns: Vec<(usize, r::ResolvedColumn)>,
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
            group_by_field_paths: HashMap::new(),
            group_by_expressions: HashMap::new(),
            group_by_written_expressions: HashMap::new(),
            aggregate_list: Vec::new(),
            grouping_call_list: Vec::new(),
            grouping_set_list: Vec::new(),
            resolved_calls: Vec::new(),
            grouped: Vec::new(),
            grouped_paths: Vec::new(),
            select_list_paths: Vec::new(),
            group_by_select_columns: Vec::new(),
            group_by_pre_exprs: Vec::new(),
            pre_aggregate_list: Vec::new(),
            pre_group_by_columns: Vec::new(),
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

    fn resolved_call_at(&self, span: Span) -> Option<&r::ResolvedColumn> {
        self.resolved_calls
            .iter()
            .find(|(at, _)| *at == span)
            .map(|(_, column)| column)
    }

    fn reads_aggregate(&self, expr: &r::Expr) -> bool {
        reads_column(expr, &|id| {
            self.aggregate_list.iter().any(|cc| cc.column.id == id)
                || self
                    .grouping_call_list
                    .iter()
                    .any(|call| call.output_column.id == id)
        })
    }

    fn field_path_key(&self, key: &r::Expr) -> Option<&r::ResolvedColumn> {
        let hash = field_path_fingerprint(key)?;
        self.group_by_field_paths
            .get(&hash)?
            .as_slice()
            .iter()
            .copied()
            .find_map(|index| {
                let candidate = &self.group_by_list[index];
                same_field_path(&candidate.expr, key).then_some(&candidate.column)
            })
    }

    fn expression_key(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.expression_key_in(expr, &self.group_by_expressions, false)
    }

    fn written_expression_key(&self, expr: &r::Expr) -> Option<&r::ResolvedColumn> {
        self.expression_key_in(expr, &self.group_by_written_expressions, true)
    }

    fn expression_key_in(
        &self,
        expr: &r::Expr,
        index: &HashMap<u64, Bucket<usize>>,
        as_written: bool,
    ) -> Option<&r::ResolvedColumn> {
        let hash = grouping_expression_fingerprint(expr)?;
        index.get(&hash)?.as_slice().iter().copied().find_map(|at| {
            let candidate = &self.group_by_list[at];
            let candidate_expr = if as_written {
                self.group_by_pre_exprs[at]
                    .as_ref()
                    .unwrap_or(&candidate.expr)
            } else {
                &candidate.expr
            };
            same_expression_for_group_by(candidate_expr, expr).then_some(&candidate.column)
        })
    }

    fn push_group_key(
        &mut self,
        column: r::ResolvedColumn,
        expr: r::Expr,
        pre_expr: Option<r::Expr>,
    ) {
        let index = self.group_by_list.len();
        if let Some(hash) = field_path_fingerprint(&expr) {
            insert_hash_index(&mut self.group_by_field_paths, hash, index);
        }
        if let Some(hash) = grouping_expression_fingerprint(&expr) {
            insert_hash_index(&mut self.group_by_expressions, hash, index);
        }
        if let Some(hash) = grouping_expression_fingerprint(pre_expr.as_ref().unwrap_or(&expr)) {
            insert_hash_index(&mut self.group_by_written_expressions, hash, index);
        }
        self.group_by_list.push(r::ComputedColumn { column, expr });
        self.group_by_pre_exprs.push(pre_expr);
    }

    fn pre_group_by_column(&self, index: usize) -> Option<&r::ResolvedColumn> {
        self.pre_group_by_columns
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, column)| column)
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

    fn produces(&self, id: usize) -> bool {
        self.group_by_list
            .iter()
            .chain(&self.aggregate_list)
            .any(|column| column.column.id == id)
    }

    fn grouped_as(&self, id: usize) -> Option<&r::ResolvedColumn> {
        self.grouped
            .iter()
            .find(|(pre, _)| *pre == id)
            .map(|(_, post)| post)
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
        let (base, names) = self.rebase_through_select_list(base, names);
        if names.is_empty() {
            self.grouped.push((base, column));
        } else {
            self.grouped_paths.push((base, names, column));
        }
    }

    fn record_grouped_path_once(&mut self, key: &r::Expr, column: r::ResolvedColumn) {
        let Some((base, names)) = field_path(key) else {
            return;
        };
        let (base, names) = self.rebase_through_select_list(base, names);
        if names.is_empty() {
            if self.grouped_as(base).is_none() {
                self.grouped.push((base, column));
            }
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

    fn grouping_call_without_group_by(&self) -> Option<Span> {
        let column = self
            .aggregate_list
            .iter()
            .find(|computed| is_grouping_call(&computed.expr))?;
        let at = self
            .resolved_calls
            .iter()
            .find(|(_, resolved)| resolved.id == column.column.id)
            .map(|(span, _)| *span)
            .expect("every hoisted aggregate call records the span it was written at");
        Some(at)
    }

    fn into_scan(mut self, input: r::Scan) -> Result<r::Scan> {
        if let Some(at) = self.grouping_call_without_group_by() {
            return Err(Error::invalid_clause_argument(
                Some(at),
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
            aggregation.grouped.push((column.id, column.clone()));
            if let Some(source) = source.filter(|source| !reads_correlated_column(source)) {
                aggregation.record_grouped_path_once(&source, column.clone());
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
        let column = self.aggregation.as_ref()?.resolved_call_at(span)?;
        Some(r::Expr::local_column_ref(column.clone()))
    }

    pub(super) fn pending_aggregate_spans(&self) -> Vec<Span> {
        let Some(aggregation) = &self.aggregation else {
            return Vec::new();
        };
        aggregation
            .aggregate_list
            .iter()
            .filter_map(|computed| {
                aggregation
                    .resolved_calls
                    .iter()
                    .find(|(_, column)| column.id == computed.column.id)
                    .map(|(span, _)| *span)
            })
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

#[derive(Clone, Copy)]
struct AggregateAndAnalyticFindings {
    contains_group_by_modifiers: bool,
    has_aggregation: bool,
    has_analytic: bool,
}

fn validate_aggregate_and_analytic_support(
    findings: AggregateAndAnalyticFindings,
    written: &str,
    context: &ExprContext,
    at: Span,
) -> Result<()> {
    if findings.contains_group_by_modifiers && !context.allows_aggregation {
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

fn reads_column(expr: &r::Expr, produced: &dyn Fn(usize) -> bool) -> bool {
    match expr {
        r::Expr::ColumnRef { column, .. } => produced(column.id),
        r::Expr::CatalogColumnRef { .. } | r::Expr::ArgumentRef { .. } => false,
        r::Expr::FunctionCall { args, .. } | r::Expr::MakeStruct { fields: args, .. } => {
            args.iter().any(|a| reads_column(a, produced))
        }
        r::Expr::ArrayAggregate(array) => {
            reads_column(&array.array, produced)
                || array
                    .pre_aggregate_computed_column_list
                    .iter()
                    .any(|cc| reads_column(&cc.expr, produced))
                || reads_column(&array.aggregate, produced)
        }
        r::Expr::AggregateFunctionCall(call) => call.args.iter().any(|a| reads_column(a, produced)),
        r::Expr::AnalyticFunctionCall(call) => call.args.iter().any(|a| reads_column(a, produced)),
        r::Expr::MakeProto { fields, .. } => fields
            .iter()
            .any(|field| reads_column(&field.expr, produced)),
        r::Expr::Cast { expr, .. }
        | r::Expr::GetStructField { expr, .. }
        | r::Expr::GetProtoField { expr, .. }
        | r::Expr::GetJsonField { expr, .. } => reads_column(expr, produced),
        r::Expr::GraphGetElementProperty(property) => reads_column(&property.expr, produced),
        r::Expr::WithExpr(with_expr) => {
            with_expr
                .assignment_list
                .iter()
                .any(|assignment| reads_column(&assignment.expr, produced))
                || reads_column(&with_expr.expr, produced)
        }
        r::Expr::Literal { .. }
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. } => false,
        r::Expr::SubqueryExpr(s) => s
            .in_expr
            .as_deref()
            .is_some_and(|e| reads_column(e, produced)),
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
