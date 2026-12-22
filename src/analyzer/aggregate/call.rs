use super::*;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::expr::special_args;
use crate::analyzer::functions::argument_value;
use crate::ascii::AsciiCase as _;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_aggregate_call(
        &mut self,
        function: Function,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (span, modifiers) = (call.span, call.modifiers);
        if self.expr_context.is_graph_measure {
            let measure = self.graph_measure.as_ref().expect("measure context");
            if measure.aggregate_depth != 0 {
                return Err(Error::unsupported("nested aggregates in a graph measure"));
            }
            if modifiers.is_some() {
                return Err(Error::unsupported("aggregate modifiers in a graph measure"));
            }
        }
        if let Some(argument) = self.take_provisional_grouping_call(&function, span) {
            return self.finish_grouping_call(span, argument);
        }
        if let Some(hoisted) = self.already_hoisted_call(span) {
            return Ok(hoisted);
        }
        self.match_recognize.begin_aggregate_call();
        let match_recognize_order = match &function {
            Function::Builtin(builtin) if builtin.orders_by_match_row_number() => {
                Some(self.match_recognize.first_last_order(&call.name, span)?)
            }
            _ => None,
        };
        if self.expr_context.horizontal_aggregation != HorizontalAggregationContext::Forbidden {
            return self.resolve_horizontal_aggregate(span, scope, modifiers, |analyzer| {
                analyzer.resolve_aggregate_call_unhoisted(function, call, scope, false, None)
            });
        }
        let call = match modifiers.and_then(|modifiers| modifiers.group_by.as_ref()) {
            Some(group_by) => self.resolve_multi_level_aggregate_call(
                function,
                call,
                scope,
                group_by,
                match_recognize_order,
            )?,
            None => self.resolve_aggregate_call_unhoisted(
                function,
                call,
                scope,
                false,
                match_recognize_order,
            )?,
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
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let Function::Builtin(builtin) = function else {
            return Err(Error::invalid_clause_argument(
                Some(call.span),
                "GROUP BY modifiers are not yet supported on user-defined functions.",
            ));
        };
        let counted = counted_aggregate(builtin, call.args);
        self.validate_aggregate_group_by(group_by, &call, counted)?;
        let enclosing = self.enter_multi_level_aggregation(scope);
        if let Err(error) = self.resolve_aggregate_group_by(group_by) {
            self.restore_enclosing_aggregation(enclosing);
            return Err(error);
        }
        let call = self.resolve_aggregate_call_unhoisted(
            function,
            call,
            scope,
            true,
            match_recognize_order,
        );
        self.leave_multi_level_aggregation(enclosing, call)
    }

    fn resolve_aggregate_call_unhoisted(
        &mut self,
        function: Function,
        mut call: UnresolvedCall<'_>,
        scope: &Scope,
        multi_level: bool,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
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
            modifiers: call.modifiers.unwrap_or(&NO_MODIFIERS),
            call: &call,
            scope: &self.aggregate_arguments_scope(scope),
            multi_level,
            before: self.resolved_call_counts(),
        };
        let args = self.in_aggregate_level(multi_level, |analyzer| {
            analyzer.resolve_exprs(call.args.iter().map(argument_value), aggregate.scope)
        })?;
        if multi_level {
            self.reject_nested_grouping(call.span)?;
        }
        let mut resolved = self.match_aggregate(&aggregate, args)?;
        let mut modifiers = if aggregate.is_routine() {
            self.resolve_inlined_aggregate_modifiers(&aggregate)?
        } else {
            self.resolve_aggregate_modifiers(&aggregate, &mut resolved)?
        };
        if let Some(column) = match_recognize_order {
            modifiers
                .order_by_item_list
                .push(crate::analyzer::order_by_item(
                    r::KeyColumnRef::local(column),
                    ast::OrderingDirection::Unspecified,
                    None,
                ));
        }
        modifiers.attach(&mut resolved, multi_level);
        if let Function::Builtin(builtin) = function {
            if builtin == BuiltinFunction::Grouping {
                if self.aggregates_into(AggregationOutput::GraphReturn) {
                    return Err(Error::invalid_clause_argument(
                        Some(call.span),
                        "GROUPING function is not allowed in RETURN",
                    ));
                }
                if self
                    .aggregation
                    .as_ref()
                    .is_some_and(|agg| agg.has_group_by)
                {
                    return self.finish_grouping_call(call.span, grouping_argument(*resolved));
                }
            }
            if self.privacy_mode() == Some(PrivacyMode::DifferentialPrivacy)
                && !is_differential_privacy_form
            {
                self.deferred_errors.defer_error_at(
                    ErrorPriority::DifferentialPrivacy,
                    call.span.start,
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
            return Err(Error::aggregate_or_analytic_not_allowed(
                Some(call.span),
                format!(
                    "Aggregate function {} not allowed in {}",
                    functions::sql_name(function, &call.name),
                    self.expr_context.error_clause()
                ),
            ));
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
            return Err(Error::invalid_clause_argument(
                Some(where_clause.span),
                format!(
                    "{} {kind} does not support WHERE modifier",
                    builtin.sql_name()
                ),
            ));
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
    ) -> Result<AggregateModifiers> {
        let (modifiers, scope) = (aggregate.modifiers, aggregate.scope);
        let span = aggregate.call.span;
        let where_expr = self.resolve_aggregate_where(aggregate)?;
        self.reject_threshold_aggregate_modifiers(modifiers, span)?;
        let having_expr = (modifiers.having.as_ref())
            .map(|having| self.resolve_multi_level_having(having, scope))
            .transpose()?;
        let having_modifier = (modifiers.having_modifier.as_ref())
            .map(|having| self.resolve_aggregate_having_modifier(aggregate, having))
            .transpose()?;
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate
            && modifiers.order_by.is_none()
            && resolved.distinct
            && aggregate.supports_order_by_arguments()
        {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Horizontal aggregates are implicitly ordered by the underlying array order unless an explicit ORDER BY is specified. An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function",
            ));
        }
        let order_by_item_list = match &modifiers.order_by {
            Some(order_by) => self.resolve_aggregate_order_by(aggregate, order_by, resolved)?,
            None => Vec::new(),
        };
        let limit = (modifiers.limit_offset.as_ref())
            .map(|limit_offset| self.resolve_aggregate_limit(aggregate, limit_offset))
            .transpose()?;
        if !aggregate.multi_level {
            self.reject_calls_nested_in_aggregate(aggregate)?;
        }
        if modifiers.null_handling.is_some() && !aggregate.supports_null_handling() {
            return Err(aggregate.null_handling_not_allowed());
        }
        Ok(AggregateModifiers {
            null_handling: null_handling_modifier(modifiers.null_handling),
            where_expr,
            having_modifier,
            having_expr,
            order_by_item_list,
            limit,
        })
    }

    fn resolve_aggregate_where(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
    ) -> Result<Option<Box<r::Expr>>> {
        (aggregate.modifiers.where_clause.as_ref())
            .map(|where_clause| {
                self.in_aggregate_arguments(|analyzer| {
                    analyzer.resolve_aggregate_where_modifier(where_clause, aggregate.scope)
                })
            })
            .transpose()
    }

    /// Resolves the modifiers of a SQL aggregate, whose calls BigQuery inlines: none but WHERE,
    /// and DISTINCT only alongside one.
    fn resolve_inlined_aggregate_modifiers(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
    ) -> Result<AggregateModifiers> {
        let (call, modifiers) = (aggregate.call, aggregate.modifiers);
        let cannot_inline = |modifier: &str| {
            Error::invalid_clause(
                Some(call.span),
                format!(
                    "SQL function inliner cannot inline aggregate function {} with {modifier} \
                     modifier",
                    call.name
                ),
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
            self.deferred_errors.defer_error(
                ErrorPriority::AggregateWhereInlining,
                cannot_inline(modifier),
            );
        }
        Ok(AggregateModifiers {
            where_expr,
            ..AggregateModifiers::default()
        })
    }

    fn resolved_call_counts(&self) -> ResolvedCallCounts {
        ResolvedCallCounts {
            aggregates: self
                .aggregation
                .as_ref()
                .map_or(0, |agg| agg.aggregate_list.len()),
            analytic: self.num_analytic_functions(),
        }
    }

    fn hoist_aggregate_call(&mut self, call: r::Expr, span: Span) -> Result<r::Expr> {
        if self.expr_context.is_graph_measure || !matches!(call, r::Expr::AggregateFunctionCall(_))
        {
            return Ok(call);
        }
        let Some(agg) = &self.aggregation else {
            return Err(Error::unsupported(
                "aggregate function call outside a SELECT (no aggregation context)",
            ));
        };
        let ordinal = agg.aggregate_list.len() + 1;
        let alias = self
            .expr_context
            .column_alias_for_top_level(span, || format!("$agg{ordinal}"));
        let producer = self.aggregation_column_producer(AGGREGATE_PRODUCER);
        let column = self.new_column_for_expr(producer, alias, &call);
        self.match_recognize.note_hoisted_aggregate();
        let agg = self.aggregation_mut();
        agg.has_aggregation = true;
        agg.resolved_calls.insert(span, column.clone());
        agg.aggregate_ids.insert(column.id);
        agg.aggregate_list.push(r::ComputedColumn {
            column: column.clone(),
            expr: call,
        });
        Ok(r::Expr::local_column_ref(column))
    }

    /// The argument of a GROUPING call that resolved as an aggregate before the GROUP BY did,
    /// whose key it can name now.
    fn take_provisional_grouping_call(
        &mut self,
        function: &Function,
        span: Span,
    ) -> Option<r::Expr> {
        let agg = self.aggregation.as_mut()?;
        if *function != Function::Builtin(BuiltinFunction::Grouping) || !agg.has_group_by {
            return None;
        }
        let id = agg.resolved_calls.get(&span)?.id;
        let mut calls = agg.aggregate_list.iter();
        let at = calls
            .position(|computed| computed.column.id == id)
            .expect("a provisional GROUPING call is in aggregate_list");
        agg.aggregate_ids.remove(id);
        match agg.aggregate_list.remove(at).expr {
            r::Expr::AggregateFunctionCall(call) => Some(grouping_argument(*call)),
            _ => unreachable!("GROUPING resolves to an aggregate function call"),
        }
    }

    fn finish_grouping_call(&mut self, span: Span, argument: r::Expr) -> Result<r::Expr> {
        let agg = self.aggregation();
        let key = agg
            .expression_key(&argument)
            .or_else(|| agg.definition_key(&argument));
        let Some(group_by_column) = key.cloned() else {
            return Err(Error::invalid_clause_argument(
                Some(span),
                GROUPING_NEEDS_A_GROUP_BY_KEY,
            ));
        };
        let name = format!("$grouping_call{}", agg.grouping_call_list.len() + 1);
        let output_column = self.new_column("$grouping_call", name, Type::Int64);
        let agg = self.aggregation_mut();
        agg.grouping_call_list.push(r::GroupingCall {
            group_by_column,
            output_column: output_column.clone(),
        });
        agg.aggregate_ids.insert(output_column.id);
        agg.resolved_calls.insert(span, output_column.clone());
        Ok(r::Expr::local_column_ref(output_column))
    }

    /// The scope for the arguments of an aggregate call in `scope`.
    pub(super) fn aggregate_arguments_scope(&self, scope: &Scope) -> Scope {
        let ungrouped = self.aggregation.as_ref().map(|agg| &agg.pre_scope);
        scope.arguments_scope(ungrouped.unwrap_or(scope).clone())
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
            post_group_by: self.expr_context.is_post_distinct,
            top_level_alias: None,
            top_level_expr: None,
            ..self.expr_context
        };
        self.match_recognize.enter_aggregate_arguments();
        if let Some(measure) = &mut self.graph_measure {
            measure.aggregate_depth += 1;
        }
        let resolved = self.in_context(context, f);
        if let Some(measure) = &mut self.graph_measure {
            measure.aggregate_depth -= 1;
        }
        self.match_recognize.leave_aggregate_arguments();
        resolved
    }

    /// Rejects the aggregate and analytic calls among an aggregate's arguments and modifiers.
    fn reject_calls_nested_in_aggregate(&self, aggregate: &ModifiedAggregate<'_>) -> Result<()> {
        let (before, span) = (aggregate.before, aggregate.call.span);
        if self.resolved_call_counts().aggregates > before.aggregates {
            return Err(Error::invalid_clause(
                Some(span),
                "Multi-level aggregation requires the enclosing aggregate function to have one \
                 or more GROUP BY modifiers.",
            ));
        }
        if self.num_analytic_functions() > before.analytic {
            return Err(Error::invalid_clause(
                Some(span),
                "Analytic functions cannot be arguments to aggregate functions",
            ));
        }
        Ok(())
    }
}

fn grouping_argument(mut call: r::AggregateCall) -> r::Expr {
    call.args.pop().expect("GROUPING requires one argument")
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
pub(super) struct ModifiedAggregate<'a> {
    pub(super) function: &'a Function,
    /// Whether `function` is the differential-privacy form of the function called.
    is_differential_privacy_form: bool,
    pub(super) modifiers: &'a ast::CallModifiers,
    pub(super) call: &'a UnresolvedCall<'a>,
    /// The scope the arguments and modifiers resolve in.
    pub(super) scope: &'a Scope,
    pub(super) multi_level: bool,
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

/// An aggregate call's resolved modifiers, before they attach to the call.
#[derive(Default)]
struct AggregateModifiers {
    null_handling: r::NullHandlingModifier,
    where_expr: Option<Box<r::Expr>>,
    having_modifier: Option<Box<r::AggregateHavingModifier>>,
    /// The HAVING clause after a multi-level aggregate's GROUP BY modifier.
    having_expr: Option<Box<r::Expr>>,
    order_by_item_list: Vec<r::OrderByItem>,
    limit: Option<Box<r::Expr>>,
}

impl AggregateModifiers {
    fn attach(self, aggregate: &mut r::AggregateCall, multi_level: bool) {
        aggregate.null_handling = self.null_handling;
        aggregate.where_expr = self.where_expr;
        aggregate.having_modifier = self.having_modifier;
        aggregate.order_by_item_list = self.order_by_item_list.into_boxed_slice();
        aggregate.limit = self.limit;
        if multi_level {
            aggregate.multi_level = Some(Box::new(r::AggregateGrouping {
                group_by_list: Vec::new(),
                hint_list: Vec::new(),
                aggregate_list: Vec::new(),
                having_expr: self.having_expr,
            }));
        }
    }
}

/// The function that `SELECT WITH DIFFERENTIAL_PRIVACY` queries look `function` up as, or its
/// name when BigQuery has no such function; `None` when they look up `function` itself.
pub(in crate::analyzer) fn differential_privacy_form(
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

pub(in crate::analyzer) fn differential_privacy_function(
    function: BuiltinFunction,
    at: Span,
) -> Result<Option<BuiltinFunction>> {
    let form = differential_privacy_form(function).transpose();
    form.map_err(|name| Error::name_not_found(Some(at), format!("Function not found: `{name}`")))
}

/// The aggregate a call to `function` counts by: COUNT whose first argument is `*` is COUNT(*),
/// even with the named arguments a differential-privacy COUNT(*) takes after it.
pub(in crate::analyzer) fn counted_aggregate(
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
        return Err(Error::invalid_clause_argument(
            Some(call.span),
            format!(
                "GROUPING function is not supported in {} queries",
                mode.sentence_label().to_lower(),
            ),
        ));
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
    Error::invalid_clause_argument(
        Some(aggregate.call.span),
        match grouping_or_filter_modifier(aggregate.modifiers) {
            Some(modifier) => format!(
                "Differential Privacy Aggregation does not support aggregate functions with \
                 {modifier} modifiers"
            ),
            None => format!(
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: {}",
                crate::function::bare_function_name(name).to_upper()
            ),
        },
    )
}
