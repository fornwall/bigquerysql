use super::*;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::expr::special_args;

impl Analyzer<'_> {
    pub(crate) fn resolve_aggregate_call(
        &mut self,
        function: Function,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (span, modifiers) = (call.span, call.modifiers);
        if self.expr_context.horizontal_aggregation != HorizontalAggregationContext::Forbidden {
            return self.resolve_horizontal_aggregate(function, call, scope);
        }
        if function == Function::Builtin(BuiltinFunction::Agg)
            && self.own_multi_level_grouping().is_some()
        {
            reject!(
                span,
                "AGG cannot be nested inside another aggregate function."
            );
        }
        let call = match modifiers.and_then(|modifiers| modifiers.group_by.as_ref()) {
            Some(group_by) => {
                self.resolve_multi_level_aggregate_call(function, call, scope, group_by)?
            }
            None => self.resolve_aggregate_call_unhoisted(function, call, scope)?,
        };
        self.hoist_aggregate_call(call, span)
    }

    /// Resolves an aggregate with a GROUP BY modifier in an aggregation of its
    /// own, whose grouping the resolved call carries.
    // Inlined, the aggregation state it holds would weigh on the frame of
    // every function call.
    #[inline(never)]
    fn resolve_multi_level_aggregate_call(
        &mut self,
        function: Function,
        call: UnresolvedCall<'_>,
        scope: &Scope,
        group_by: &ast::GroupBy,
    ) -> Result<r::Expr> {
        let builtin = match function {
            Function::Builtin(builtin) if builtin != BuiltinFunction::AiAgg => builtin,
            _ => reject!(
                call.span,
                "GROUP BY modifiers are not yet supported on user-defined functions."
            ),
        };
        let counted = counted_aggregate(builtin, call.args);
        self.validate_aggregate_group_by(group_by, &call, counted)?;
        let enclosing = self.enter_multi_level_aggregation(scope);
        let grouped = self.resolve_aggregate_group_by(group_by);
        let call =
            grouped.and_then(|()| self.resolve_aggregate_call_unhoisted(function, call, scope));
        self.leave_multi_level_aggregation(enclosing, call)
    }

    pub(super) fn resolve_aggregate_call_unhoisted(
        &mut self,
        function: Function,
        mut call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let modifiers = call.modifiers.unwrap_or(&NO_MODIFIERS);
        let multi_level = modifiers.group_by.is_some();
        let (function, is_differential_privacy_form) = match function {
            Function::Builtin(builtin) => {
                let (builtin, is_form) =
                    under_privacy_mode(builtin, &mut call, self.privacy_mode())?;
                (Function::Builtin(builtin), is_form)
            }
            function @ Function::UserDefined(_) => (function, false),
        };
        let aggregate = ModifiedAggregate {
            function: &function,
            is_differential_privacy_form,
            modifiers,
            call: &call,
            scope: &self.aggregate_arguments_scope(scope),
            multi_level,
            before: self.resolved_call_counts(),
        };
        let args = self.in_aggregate_level(multi_level, |analyzer| {
            analyzer.resolve_arguments(call.args, aggregate.scope)
        })?;
        if multi_level {
            self.reject_nested_grouping(call.span)?;
        }
        let mut resolved = self.match_aggregate(&aggregate, args)?;
        if aggregate.is_routine() {
            resolved.where_expr = self.resolve_inlined_aggregate_modifiers(&aggregate)?;
        } else {
            self.resolve_aggregate_modifiers(&aggregate, &mut resolved)?;
        }
        if let Some(order) = self.match_row_order(&aggregate, scope, &resolved.args) {
            resolved.order_by_item_list.push(order);
        }
        if let Function::Builtin(builtin) = function {
            if builtin == BuiltinFunction::Grouping {
                if self.aggregating_graph_operator() == Some("RETURN") {
                    reject!(call.span, "GROUPING function is not allowed in RETURN");
                }
                if self.expr_context.is_graph_measure {
                    reject!(
                        call.span,
                        "GROUPING function is not supported in a MEASURE expression"
                    );
                }
                if self.open_aggregation().is_some_and(|agg| agg.has_group_by) {
                    let argument = resolved.args.last();
                    let argument = argument.expect("GROUPING requires one argument");
                    return self.finish_grouping_call(call.span, argument);
                }
            }
            if self.privacy_mode() == Some(PrivacyMode::DifferentialPrivacy)
                && !is_differential_privacy_form
            {
                self.deferred_errors.defer(
                    Before::Rules,
                    unsupported_in_differential_privacy(&aggregate),
                );
            }
        }
        resolved.hint_list = call.hint_list;
        Ok(r::Expr::AggregateFunctionCall(resolved))
    }

    /// Matches an aggregate's resolved arguments against its signatures, then rejects what the
    /// matched call decides before any modifier resolves.
    fn match_aggregate(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
        args: Vec<r::Expr>,
    ) -> Result<Box<r::AggregateCall>> {
        let (function, call) = (aggregate.function, aggregate.call);
        let resolved = match function {
            Function::Builtin(builtin) => {
                let matched = functions::Call::written(*builtin, call, args, self.fold_env());
                functions::resolve_call(matched, call.distinct)?
            }
            Function::UserDefined(function) => {
                self.match_user_defined_call(function, call, args)?
            }
        };
        call.args.reject_alias(call.path)?;
        self.uses.measure_aggregate |= *function == Function::Builtin(BuiltinFunction::Agg);

        let has_analytic_argument = self.num_analytic_functions() > aggregate.before.analytic;
        if !self.expr_context.allows_aggregation && !has_analytic_argument {
            reject!(
                call.span,
                "Aggregate function {} not allowed in {}",
                functions::sql_name(function, &call.name),
                self.expr_context.error_clause()
            );
        }
        if call.distinct
            && let Function::Builtin(builtin) = function
            && !builtin.definition().distinct
        {
            return Err(aggregate.modifier_in_arguments("DISTINCT", call.span));
        }
        if call.distinct {
            reject_ungroupable_distinct_argument(&resolved.args, "Aggregate functions", call.span)?;
        }
        if let Function::Builtin(builtin) = function
            && let Some(where_clause) = &aggregate.modifiers.where_clause
            && (aggregate.is_differential_privacy_form || !builtin.definition().clause_modifiers)
        {
            let kind = if aggregate.is_differential_privacy_form {
                "Anonymization / Differential Privacy Function"
            } else {
                "Function"
            };
            reject!(
                where_clause.span,
                "{} {kind} does not support WHERE modifier",
                builtin.sql_name()
            );
        }
        Ok(resolved.into_aggregate(call.distinct, call.error_mode))
    }

    /// Resolves the modifiers written inside an aggregate call's parentheses
    /// in the order their errors take precedence, then rejects aggregate and
    /// analytic calls nested in the call unless it is multi-level.
    fn resolve_aggregate_modifiers(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
        resolved: &mut r::AggregateCall,
    ) -> Result<()> {
        let (modifiers, scope) = (aggregate.modifiers, aggregate.scope);
        let span = aggregate.call.span;
        resolved.where_expr = self.resolve_aggregate_where(aggregate)?;
        self.reject_threshold_aggregate_modifiers(modifiers, span)?;
        if let Some(mode) = self.privacy_mode()
            && *aggregate.function == Function::Builtin(BuiltinFunction::Agg)
        {
            let mode = match mode {
                PrivacyMode::DifferentialPrivacy => "Differential Privacy",
                PrivacyMode::AggregationThreshold => "Aggregation Threshold",
            };
            reject!(span, "{mode} Aggregation does not support the AGG function");
        }
        let having_expr = match &modifiers.having {
            Some(having) => Some(self.resolve_multi_level_having(having, scope)?),
            None => None,
        };
        if aggregate.multi_level {
            resolved.multi_level = Some(Box::new(r::AggregateGrouping {
                group_by_list: Vec::new(),
                hint_list: Vec::new(),
                aggregate_list: Vec::new(),
                having_expr,
            }));
        }
        if let Some(having) = &modifiers.having_modifier {
            let having = self.resolve_aggregate_having_modifier(aggregate, having)?;
            resolved.having_modifier = Some(having);
        }
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate
            && modifiers.order_by.is_none()
            && resolved.distinct
            && aggregate.supports_order_by_arguments()
        {
            reject!(
                span,
                "Horizontal aggregates are implicitly ordered by the underlying array order \
                 unless an explicit ORDER BY is specified. An aggregate function that has both \
                 DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments \
                 to the function"
            );
        }
        if let Some(order_by) = &modifiers.order_by {
            resolved.order_by_item_list =
                self.resolve_aggregate_order_by(aggregate, order_by, resolved)?;
        }
        if let Some(limit_offset) = &modifiers.limit_offset {
            resolved.limit = Some(self.resolve_aggregate_limit(aggregate, limit_offset)?);
        }
        if !aggregate.multi_level {
            self.reject_calls_nested_in_aggregate(aggregate)?;
        }
        if modifiers.null_handling.is_some() && !aggregate.supports_null_handling() {
            return Err(aggregate.null_handling_not_allowed());
        }
        resolved.null_handling = null_handling_modifier(modifiers.null_handling);
        Ok(())
    }

    fn resolve_aggregate_where(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
    ) -> Result<Option<Box<r::Expr>>> {
        let Some(where_clause) = &aggregate.modifiers.where_clause else {
            return Ok(None);
        };
        self.in_aggregate_arguments(|analyzer| {
            analyzer.resolve_aggregate_where_modifier(where_clause, aggregate.scope)
        })
        .map(Some)
    }

    /// Resolves the WHERE modifier of a SQL aggregate, whose calls BigQuery inlines with no other
    /// modifier but DISTINCT, and that only alongside a WHERE.
    fn resolve_inlined_aggregate_modifiers(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
    ) -> Result<Option<Box<r::Expr>>> {
        let (call, modifiers) = (aggregate.call, aggregate.modifiers);
        let cannot_inline = |modifier: &str| {
            invalid!(
                call.span,
                "SQL function inliner cannot inline aggregate function {} with {modifier} modifier",
                call.name
            )
        };
        if call.error_mode == r::ErrorMode::SafeErrorMode {
            return Err(cannot_inline("SAFE mode"));
        }
        if call.distinct && modifiers.where_clause.is_none() {
            return Err(cannot_inline("DISTINCT"));
        }
        if modifiers.having_modifier.is_some() {
            return Err(cannot_inline("HAVING"));
        }
        if let Some(order_by) = &modifiers.order_by {
            return Err(aggregate.modifier_in_arguments("ORDER BY", order_by.span));
        }
        if let Some(limit) = &modifiers.limit_offset {
            return Err(aggregate.modifier_in_arguments("LIMIT", limit.span));
        }
        if modifiers.null_handling.is_some() {
            return Err(aggregate.null_handling_not_allowed());
        }
        let where_expr = self.resolve_aggregate_where(aggregate)?;
        self.reject_calls_nested_in_aggregate(aggregate)?;
        if where_expr.is_some() {
            let modifier = if call.distinct {
                "DISTINCT"
            } else {
                "WHERE filter"
            };
            self.deferred_errors
                .defer(Before::Rules, cannot_inline(modifier));
        }
        Ok(where_expr)
    }

    fn resolved_call_counts(&self) -> ResolvedCallCounts {
        let aggregation = self.open_aggregation();
        let measure = self.graph_measure.as_ref();
        ResolvedCallCounts {
            aggregates: aggregation.map_or(0, |agg| agg.aggregate_list.len())
                + measure.map_or(0, |measure| measure.aggregates),
            analytic: self.num_analytic_functions(),
        }
    }

    fn hoist_aggregate_call(&mut self, call: r::Expr, span: Span) -> Result<r::Expr> {
        if !matches!(call, r::Expr::AggregateFunctionCall(_)) {
            return Ok(call);
        }
        if self.expr_context.is_graph_measure {
            let context = self.graph_measure.as_mut().expect("measure context");
            context.aggregates += 1;
            return Ok(call);
        }
        let Some(agg) = self.open_aggregation() else {
            return Err(Error::unsupported(
                "aggregate function call outside a SELECT (no aggregation context)",
            ));
        };
        let ordinal = agg.aggregate_list.len() + 1;
        let alias = self
            .expr_context
            .column_alias_for_top_level(span, || numbered_name("$agg", ordinal));
        let producer = self.aggregation_column_producer(AGGREGATE_PRODUCER);
        let is_grouping = is_grouping_call(&call);
        let computed = self.compute_column(producer, alias, call);
        let column = computed.column.clone();
        self.note_aggregate_column(&column);
        if is_grouping {
            self.note_row_read(self.enclosing_queries.len(), Some(&column), &[]);
        }
        let agg = self.aggregation_mut();
        agg.has_aggregation = true;
        if is_grouping {
            agg.provisional_grouping_calls.push((column.id, span));
        }
        // The aggregates nested in a multi-level one range over the same rows.
        if !agg.is_multi_level
            && let Some(Some(variable)) = agg.row_range.take()
        {
            agg.pattern_variables.push((column.id, variable));
        }
        agg.aggregate_list.push(computed);
        Ok(r::Expr::local_column_ref(column))
    }

    fn note_aggregate_column(&mut self, column: &r::ResolvedColumn) {
        let calls = CallKinds {
            aggregate: true,
            analytic: false,
        };
        self.note_column_calls(column, calls);
        self.aggregation_mut().column_ids.insert(column.id);
    }

    /// Makes the GROUPING calls that resolved before the GROUP BY did name its keys. One that names
    /// none stays as it is, as do all where there is no GROUP BY.
    pub(crate) fn finish_provisional_grouping_calls(&mut self) {
        let agg = self.aggregation_mut();
        if !agg.has_group_by {
            return;
        }
        let calls = std::mem::take(&mut agg.provisional_grouping_calls);
        for (id, span) in calls {
            let agg = self.aggregation();
            let mut aggregates = agg.aggregate_list.iter();
            let at = aggregates.position(|computed| computed.column.id == id);
            let at = at.expect("a provisional GROUPING call is in aggregate_list");
            let call = agg.aggregate_list[at].expr.as_aggregate_call();
            let argument = call.and_then(|call| call.args.last());
            let key = argument.and_then(|argument| agg.key_of_grouping_call(argument));
            if let Some(key) = key.cloned() {
                let output = self.add_grouping_call(key);
                let agg = self.aggregation_mut();
                agg.aggregate_list.remove(at);
                agg.grouped.insert(id, output);
            } else {
                self.aggregation_mut()
                    .provisional_grouping_calls
                    .push((id, span));
            }
        }
    }

    fn finish_grouping_call(&mut self, span: Span, argument: &r::Expr) -> Result<r::Expr> {
        let Some(key) = self.aggregation().key_of_grouping_call(argument).cloned() else {
            reject!(span, "{GROUPING_NEEDS_A_GROUP_BY_KEY}");
        };
        Ok(r::Expr::local_column_ref(self.add_grouping_call(key)))
    }

    fn add_grouping_call(&mut self, group_by_column: r::ResolvedColumn) -> r::ResolvedColumn {
        let ordinal = self.aggregation().grouping_call_list.len() + 1;
        let name = numbered_name("$grouping_call", ordinal);
        let output_column = self.new_column("$grouping_call", name, Type::Int64);
        let calls = &mut self.aggregation_mut().grouping_call_list;
        calls.push(r::GroupingCall {
            group_by_column,
            output_column: output_column.clone(),
        });
        self.note_aggregate_column(&output_column);
        output_column
    }

    /// The scope for the arguments of an aggregate call in `scope`.
    pub(super) fn aggregate_arguments_scope(&self, scope: &Scope) -> Scope {
        let ungrouped = self.open_aggregation().map(|agg| &agg.pre_scope);
        scope.arguments_scope(ungrouped)
    }

    pub(super) fn in_aggregate_arguments<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let context = ExprContext {
            analytic: match self.expr_context.analytic {
                AnalyticContext::Forbidden => AnalyticContext::Forbidden,
                _ => AnalyticContext::Allowed,
            },
            stage: match self.expr_context.stage {
                Stage::AfterDistinct => Stage::AfterDistinct,
                _ => Stage::BeforeGrouping,
            },
            select_item: None,
            ..self.expr_context
        };
        self.in_context(context, f)
    }

    /// Rejects the aggregate and analytic calls among an aggregate's arguments and modifiers.
    fn reject_calls_nested_in_aggregate(&self, aggregate: &ModifiedAggregate<'_>) -> Result<()> {
        let (before, span) = (aggregate.before, aggregate.call.span);
        if self.resolved_call_counts().aggregates > before.aggregates {
            reject!(
                span,
                "Multi-level aggregation requires the enclosing aggregate function to have one or \
                 more GROUP BY modifiers."
            );
        }
        if self.num_analytic_functions() > before.analytic {
            reject!(
                span,
                "Analytic functions cannot be arguments to aggregate functions"
            );
        }
        Ok(())
    }
}

impl Aggregation {
    fn key_of_grouping_call(&self, argument: &r::Expr) -> Option<&r::ResolvedColumn> {
        (self.expression_key(argument)).or_else(|| self.definition_key(argument))
    }
}

/// The modifiers of a call that has none.
static NO_MODIFIERS: ast::CallModifiers = ast::CallModifiers {
    null_handling: None,
    where_clause: None,
    having_modifier: None,
    group_by: None,
    having: None,
    clamped_between: None,
    with_report: None,
    order_by: None,
    limit_offset: None,
};

/// An aggregate call, whose modifiers resolve after its arguments.
#[derive(Clone, Copy)]
pub(crate) struct ModifiedAggregate<'a> {
    pub(crate) function: &'a Function,
    /// Whether `function` is the differential-privacy form of the function called.
    is_differential_privacy_form: bool,
    pub(crate) modifiers: &'a ast::CallModifiers,
    pub(crate) call: &'a UnresolvedCall<'a>,
    /// The scope the arguments and modifiers resolve in.
    pub(crate) scope: &'a Scope,
    pub(crate) multi_level: bool,
    /// The calls resolved before the arguments, to reject calls nested in the
    /// arguments and modifiers.
    before: ResolvedCallCounts,
}

/// How many aggregate calls the enclosing aggregation holds and how many
/// analytic calls have resolved.
#[derive(Clone, Copy)]
struct ResolvedCallCounts {
    aggregates: usize,
    analytic: usize,
}

/// The function that `SELECT WITH DIFFERENTIAL_PRIVACY` queries look `function` up as, or its
/// name when BigQuery has no such function; `None` when they look up `function` itself.
pub(crate) fn differential_privacy_form(
    function: BuiltinFunction,
) -> Option<std::result::Result<BuiltinFunction, String>> {
    use BuiltinFunction as B;
    Some(Ok(match function {
        B::Count => B::InternalDifferentialPrivacyCount,
        B::InternalCountStar => B::InternalDifferentialPrivacyCountStar,
        B::Sum => B::InternalDifferentialPrivacySum,
        B::Avg => B::InternalDifferentialPrivacyAvg,
        B::PercentileCont => B::InternalDifferentialPrivacyPercentileCont,
        B::VarPop | B::StddevPop | B::ApproxQuantiles | B::ApproxCountDistinct => {
            return Some(Err(format!("$differential_privacy_{}", function.name())));
        }
        _ => return None,
    }))
}

pub(crate) fn differential_privacy_function(
    function: BuiltinFunction,
    at: Span,
) -> Result<Option<BuiltinFunction>> {
    let form = differential_privacy_form(function).transpose();
    form.map_err(|name| Error::name_not_found(at, format!("Function not found: `{name}`")))
}

/// The aggregate a call to `function` counts by: COUNT whose first argument is `*` is COUNT(*),
/// even with the named arguments a differential-privacy COUNT(*) takes after it.
pub(crate) fn counted_aggregate(
    function: BuiltinFunction,
    args: CallArguments<'_>,
) -> BuiltinFunction {
    if function == BuiltinFunction::Count && args.starts_with_star() {
        BuiltinFunction::InternalCountStar
    } else {
        function
    }
}

/// Makes `call`, of `function`, the one that resolves under the statement's privacy mode; returns
/// its function and whether that is the differential-privacy form of `function`.
fn under_privacy_mode(
    function: BuiltinFunction,
    call: &mut UnresolvedCall<'_>,
    privacy_mode: Option<PrivacyMode>,
) -> Result<(BuiltinFunction, bool)> {
    if let Some(mode) = privacy_mode
        && function == BuiltinFunction::Grouping
    {
        reject!(
            call.span,
            "GROUPING function is not supported in {} queries",
            mode.sentence_label().to_lower()
        );
    }
    let form = if privacy_mode != Some(PrivacyMode::DifferentialPrivacy) {
        None
    } else if counted_aggregate(function, call.args) == BuiltinFunction::InternalCountStar {
        call.args = call.args.without_first();
        Some(BuiltinFunction::InternalDifferentialPrivacyCountStar)
    } else {
        differential_privacy_function(function, call.span)?
    };
    match form {
        Some(form) => {
            call.name = form.name().into();
            Ok((form, true))
        }
        None => Ok((special_args::rewrite_count_star(function, call)?, false)),
    }
}

fn unsupported_in_differential_privacy(aggregate: &ModifiedAggregate<'_>) -> Error {
    let name = &aggregate.call.name;
    invalid!(
        aggregate.call.span,
        "{}",
        match grouping_or_filter_modifier(aggregate.modifiers) {
            Some(modifier) => format!(
                "Differential Privacy Aggregation does not support aggregate functions with \
                 {modifier} modifiers"
            ),
            None => format!(
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: {}",
                crate::function::bare_function_name(name).to_upper()
            ),
        }
    )
}
