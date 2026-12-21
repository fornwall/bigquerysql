use super::*;
use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::{UnresolvedCall, UserDefinedMatch, attach_call_hints};
use crate::analyzer::expr::special_args;
use crate::analyzer::functions::argument_value;
use crate::ascii::AsciiCase as _;
use crate::function::{Function, UserDefinedFunction};

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_aggregate_call(
        &mut self,
        function: BuiltinFunction,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (name, span, modifiers) = (call.name, call.span, call.modifiers);
        if self.expr_context.is_graph_measure {
            let measure = self.graph_measure.as_ref().expect("measure context");
            if measure.aggregate_depth != 0 {
                return Err(Error::unsupported("nested aggregates in a graph measure"));
            }
            if modifiers.is_some() {
                return Err(Error::unsupported("aggregate modifiers in a graph measure"));
            }
        }
        if let Some(argument) = self.take_provisional_grouping_call(function, span) {
            return self.finish_grouping_call(span, argument);
        }
        if let Some(hoisted) = self.already_hoisted_call(span) {
            return Ok(hoisted);
        }
        self.match_recognize.begin_aggregate_call();
        let match_recognize_order = if function.orders_by_match_row_number() {
            Some(self.match_recognize.first_last_order(name, span)?)
        } else {
            None
        };
        for arg in call.args.iter() {
            if let ast::Expr::ExpressionWithAlias { alias, .. } = arg {
                return Err(Error::invalid_clause_argument(
                    Some(alias.span),
                    format!("Unexpected function call argument alias found at {name}"),
                ));
            }
        }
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
        function: BuiltinFunction,
        call: UnresolvedCall<'_>,
        scope: &Scope,
        group_by: &ast::GroupBy,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        self.validate_aggregate_group_by(
            group_by,
            call.modifiers,
            counted_aggregate(function, call.args),
            call.name,
            call.span,
        )?;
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
        function: BuiltinFunction,
        call: UnresolvedCall<'_>,
        scope: &Scope,
        multi_level: bool,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let UnresolvedCall {
            name,
            args,
            distinct,
            span,
            error_mode,
            modifiers,
            hint_list,
            ..
        } = call;
        let aggregate = BuiltinAggregate::under_privacy_mode(
            function,
            name,
            args,
            distinct,
            span,
            self.privacy_mode(),
        )?;
        let pre_scope = self.aggregation.as_ref().map(|a| a.pre_scope.clone());
        let context = CallContext {
            modifiers: modifiers.unwrap_or(&NO_MODIFIERS),
            distinct,
            span,
            error_mode,
            hint_list,
            scope: pre_scope.as_ref().unwrap_or(scope),
            multi_level,
            before: self.resolved_call_counts(),
        };
        let resolved_args = self.in_aggregate_level(multi_level, |analyzer| {
            aggregate
                .args
                .iter()
                .map(|a| analyzer.resolve_expr(argument_value(a), context.scope))
                .collect::<Result<Vec<_>>>()
        })?;
        let mut call = self.match_builtin_aggregate(&aggregate, resolved_args, &context)?;
        let modifiers = self.resolve_aggregate_modifiers(
            ModifiedAggregate::Builtin(aggregate.function, aggregate.name),
            &mut call,
            &context,
        )?;
        self.finish_builtin_aggregate_call(
            &aggregate,
            call,
            modifiers,
            context,
            match_recognize_order,
        )
    }

    /// Matches a builtin aggregate's resolved arguments against its signatures,
    /// then rejects what the matched call decides before any modifier resolves.
    fn match_builtin_aggregate(
        &mut self,
        aggregate: &BuiltinAggregate<'_>,
        resolved_args: Vec<r::Expr>,
        context: &CallContext<'_>,
    ) -> Result<r::Expr> {
        let BuiltinAggregate {
            function,
            name,
            args,
            ..
        } = *aggregate;
        let span = context.span;
        let arg_span = |index| args.get(index).map(ast::Expr::span);
        functions::reject_measure_arguments(Some(function), &resolved_args, &arg_span, span)?;
        if context.multi_level {
            self.reject_nested_grouping(span)?;
        }
        let call = functions::Call {
            source_name: name,
            chained: args.chained_base().is_some(),
            ..functions::Call::new(function, resolved_args, &arg_span, span, self.fold_env())
        }
        .bind_names(args, span)?;
        let call = functions::resolve_aggregate_call(call, context.distinct, context.error_mode)?;
        self.uses.measure_aggregate |= function == BuiltinFunction::Agg;

        let has_analytic_argument = self.num_analytic_functions() > context.before.analytic;
        if !self.expr_context.allows_aggregation && !has_analytic_argument {
            return Err(Error::aggregate_or_analytic_not_allowed(
                Some(span),
                format!(
                    "Aggregate function {} not allowed in {}",
                    function.sql_name_as(name),
                    self.expr_context.error_clause()
                ),
            ));
        }
        if context.distinct && !function.definition().distinct {
            return Err(builtin_modifier_in_arguments(
                function, name, "DISTINCT", span,
            ));
        }
        if context.distinct
            && let Some(aggregate) = call.as_aggregate_call()
        {
            reject_ungroupable_distinct_argument(&aggregate.args, "Aggregate functions", span)?;
        }
        if let Some(where_clause) = &context.modifiers.where_clause
            && (aggregate.is_differential_privacy_variant || !function.definition().where_modifier)
        {
            let label = if aggregate.is_differential_privacy_variant {
                format!(
                    "{} Anonymization / Differential Privacy Function",
                    function.sql_name()
                )
            } else {
                format!("{} Function", function.sql_name())
            };
            return Err(Error::invalid_clause_argument(
                Some(where_clause.span),
                format!("{label} does not support WHERE modifier"),
            ));
        }
        Ok(call)
    }

    /// Rejects what a builtin aggregate's modifiers decide together with the
    /// call, then attaches them; a GROUPING call under a GROUP BY becomes its
    /// grouping column instead.
    fn finish_builtin_aggregate_call(
        &mut self,
        aggregate: &BuiltinAggregate<'_>,
        mut call: r::Expr,
        mut modifiers: AggregateModifiers,
        context: CallContext<'_>,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let function = aggregate.function;
        let span = context.span;
        let null_handling = null_handling_modifier(context.modifiers.null_handling);
        if null_handling != r::NullHandlingModifier::DefaultNullHandling
            && !function.window().is_some_and(|window| window.null_handling)
        {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {}",
                    function.null_handling_error_name(aggregate.name)
                ),
            ));
        }
        if function == BuiltinFunction::Grouping
            && self.aggregates_into(AggregationOutput::GraphReturn)
        {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "GROUPING function is not allowed in RETURN",
            ));
        }
        if function == BuiltinFunction::Grouping
            && self
                .aggregation
                .as_ref()
                .is_some_and(|agg| agg.has_group_by)
        {
            return self.finish_grouping_call(span, grouping_argument(call));
        }
        if let r::Expr::AggregateFunctionCall(resolved) = &mut call {
            resolved.null_handling = null_handling;
            if let Some(column) = match_recognize_order {
                modifiers
                    .order_by_item_list
                    .push(crate::analyzer::order_by_item(
                        r::KeyColumnRef::local(column),
                        crate::ast::OrderingDirection::Unspecified,
                        None,
                    ));
            }
            modifiers.attach(resolved, context.multi_level);
        }

        if aggregate.privacy_mode == Some(PrivacyMode::DifferentialPrivacy)
            && !aggregate.is_differential_privacy_variant
        {
            self.deferred_errors.defer_error(
                ErrorPriority::DifferentialPrivacyFunction,
                unsupported_in_differential_privacy(aggregate.name, context.modifiers, span),
            );
        }
        attach_call_hints(call, context.hint_list)
    }

    /// Resolves the modifiers written inside an aggregate call's parentheses
    /// in the order their errors take precedence, then rejects aggregate and
    /// analytic calls nested in the call unless it is multi-level.
    fn resolve_aggregate_modifiers(
        &mut self,
        subject: ModifiedAggregate<'_>,
        call: &mut r::Expr,
        context: &CallContext<'_>,
    ) -> Result<AggregateModifiers> {
        let (modifiers, scope) = (context.modifiers, context.scope);
        let where_expr = modifiers
            .where_clause
            .as_ref()
            .map(|where_clause| {
                self.in_aggregate_arguments(|analyzer| {
                    analyzer.resolve_aggregate_where_modifier(where_clause, scope)
                })
            })
            .transpose()?;
        self.reject_threshold_aggregate_modifiers(modifiers, context.span)?;
        let having_expr = modifiers
            .having
            .as_ref()
            .map(|having| self.resolve_multi_level_having(having, scope))
            .transpose()?;
        let having_modifier = modifiers
            .having_modifier
            .as_ref()
            .map(|having| self.resolve_aggregate_having_modifier(subject, having, scope))
            .transpose()?;
        if let ModifiedAggregate::Builtin(function, _) = subject
            && self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate
            && modifiers.order_by.is_none()
            && context.distinct
            && function.supports_order_by_arguments()
        {
            return Err(Error::invalid_clause_argument(
                Some(context.span),
                "Horizontal aggregates are implicitly ordered by the underlying array order unless an explicit ORDER BY is specified. An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function",
            ));
        }
        let order_by_item_list = match &modifiers.order_by {
            Some(order_by) => self.resolve_aggregate_order_by(subject, order_by, call, context)?,
            None => Vec::new(),
        };
        let limit = modifiers
            .limit_offset
            .as_ref()
            .map(|limit_offset| self.resolve_aggregate_limit(subject, limit_offset))
            .transpose()?;
        if !context.multi_level {
            self.reject_aggregation_nested_in_aggregate_arguments(context.before, context.span)?;
        }
        Ok(AggregateModifiers {
            where_expr,
            having_modifier,
            having_expr,
            order_by_item_list,
            limit,
        })
    }

    pub(in crate::analyzer) fn resolve_user_defined_aggregate_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (span, modifiers) = (call.span, call.modifiers);
        if self.expr_context.horizontal_aggregation != HorizontalAggregationContext::Forbidden {
            return self.resolve_horizontal_aggregate(span, scope, modifiers, |analyzer| {
                analyzer.resolve_user_defined_aggregate_call_unhoisted(function, call, scope)
            });
        }
        let call = self.resolve_user_defined_aggregate_call_unhoisted(function, call, scope)?;
        self.hoist_aggregate_call(call, span)
    }

    fn resolve_user_defined_aggregate_call_unhoisted(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let UnresolvedCall {
            args,
            distinct,
            span,
            error_mode,
            modifiers,
            hint_list,
            ..
        } = call;
        if modifiers.is_some_and(|modifiers| modifiers.group_by.is_some()) {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "GROUP BY modifiers are not yet supported on user-defined functions.",
            ));
        }
        if let Some(hoisted) = self.already_hoisted_call(span) {
            return Ok(hoisted);
        }
        self.match_recognize.begin_aggregate_call();
        let modifiers = modifiers.unwrap_or(&NO_MODIFIERS);
        self.reject_threshold_aggregate_modifiers(modifiers, span)?;

        let pre_scope = self.aggregation.as_ref().map(|a| a.pre_scope.clone());
        let context = CallContext {
            modifiers,
            distinct,
            span,
            error_mode,
            hint_list,
            scope: pre_scope.as_ref().unwrap_or(scope),
            multi_level: false,
            before: self.resolved_call_counts(),
        };
        let resolved_args = self.in_aggregate_arguments(|analyzer| {
            args.iter()
                .map(|a| analyzer.resolve_expr(argument_value(a), context.scope))
                .collect::<Result<Vec<_>>>()
        })?;
        let name = function.name_path().join(".");
        let matched =
            self.match_user_defined_aggregate(&function, &name, args, resolved_args, span)?;
        match function.catalog_function_options() {
            Some(options) => {
                self.finish_catalog_aggregate_call(function, options, matched, context)
            }
            None => self.finish_inlined_aggregate_call(function, &name, matched, context),
        }
    }

    /// Matches a user-defined aggregate's resolved arguments against its
    /// signature and rejects arguments its definition does not accept.
    fn match_user_defined_aggregate(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        name: &str,
        args: CallArguments<'_>,
        resolved_args: Vec<r::Expr>,
        span: Span,
    ) -> Result<UserDefinedMatch> {
        let arg_span = |index| args.get(index).map(ast::Expr::span);
        functions::reject_measure_arguments(None, &resolved_args, &arg_span, span)?;
        if resolved_args.iter().any(|arg| arg.ty().contains_measure()) {
            return Err(Error::unsupported(
                "user-defined aggregate function arguments containing graph measures",
            ));
        }
        let names = args.names();
        let matched = self.match_user_defined_call(function, resolved_args, &names, span)?;
        for (index, arg) in matched.args.iter().enumerate() {
            let position = matched.source_positions[index];
            let argument_span = arg_span(position).unwrap_or(span);
            if matched.not_aggregate.contains(&index)
                && !matches!(
                    functions::remove_wrapping_casts(arg),
                    r::Expr::Literal { .. } | r::Expr::Parameter { .. }
                )
            {
                let label = if names[position].is_some() {
                    let parameters = matched.signature.arguments(&matched.args);
                    let name = parameters[index]
                        .name()
                        .expect("a bound named argument has a declared signature name");
                    format!("'{name}'")
                } else {
                    (index + 1).to_string()
                };
                return Err(Error::invalid_clause_argument(
                    Some(argument_span),
                    format!("Argument {label} to {name} must be a literal or query parameter"),
                ));
            }
            if arg.value_collation().is_specified() && function.is_sql_function() {
                functions::reject_sql_argument_annotations(
                    arg,
                    function.sql_parameter_name(index),
                    argument_span,
                )?;
            }
        }
        if !self.expr_context.allows_aggregation {
            return Err(Error::aggregate_or_analytic_not_allowed(
                Some(span),
                format!(
                    "Aggregate function {name} not allowed in {}",
                    self.expr_context.error_clause()
                ),
            ));
        }
        Ok(matched)
    }

    fn finish_catalog_aggregate_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        options: crate::catalog::CatalogFunctionOptions,
        matched: UserDefinedMatch,
        context: CallContext<'_>,
    ) -> Result<r::Expr> {
        if context.distinct {
            reject_ungroupable_distinct_argument(
                &matched.args,
                "Aggregate functions",
                context.span,
            )?;
        }
        let mut call = r::Expr::AggregateFunctionCall(user_defined_aggregate(
            Arc::clone(&function),
            matched,
            &context,
        ));
        let subject = ModifiedAggregate::Catalog {
            function: function.as_ref(),
            options,
        };
        let modifiers = self.resolve_aggregate_modifiers(subject, &mut call, &context)?;
        if context.modifiers.null_handling.is_some()
            && !options.window.is_some_and(|window| window.null_handling)
        {
            return Err(Error::invalid_clause(
                Some(context.span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {}",
                    function.sql_name()
                ),
            ));
        }
        if let r::Expr::AggregateFunctionCall(aggregate) = &mut call {
            modifiers.attach(aggregate, false);
        }
        attach_call_hints(call, context.hint_list)
    }

    /// Finishes a SQL aggregate the inliner expands, which takes no modifier
    /// but WHERE, and DISTINCT only alongside one.
    fn finish_inlined_aggregate_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        name: &str,
        matched: UserDefinedMatch,
        context: CallContext<'_>,
    ) -> Result<r::Expr> {
        let CallContext {
            modifiers,
            distinct,
            span,
            ..
        } = context;
        if context.error_mode == r::ErrorMode::SafeErrorMode {
            return Err(inliner_cannot_inline(name, "SAFE mode", span));
        }
        if distinct && modifiers.where_clause.is_none() {
            return Err(inliner_cannot_inline(name, "DISTINCT", span));
        }
        if modifiers.having_modifier.is_some() {
            return Err(inliner_cannot_inline(name, "HAVING", span));
        }
        if let Some(order_by) = &modifiers.order_by {
            return Err(user_defined_modifier_in_arguments(
                name,
                "ORDER BY",
                order_by.span,
            ));
        }
        if let Some(limit) = &modifiers.limit_offset {
            return Err(user_defined_modifier_in_arguments(
                name, "LIMIT", limit.span,
            ));
        }
        if modifiers.null_handling.is_some() {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {name}"
                ),
            ));
        }
        let where_expr = modifiers
            .where_clause
            .as_ref()
            .map(|where_clause| {
                self.in_aggregate_arguments(|analyzer| {
                    analyzer.resolve_aggregate_where_modifier(where_clause, context.scope)
                })
            })
            .transpose()?;
        self.reject_aggregation_nested_in_aggregate_arguments(context.before, span)?;
        if where_expr.is_some() {
            self.deferred_errors.defer_error(
                ErrorPriority::AggregateWhereInlining,
                inliner_cannot_inline(
                    name,
                    if distinct { "DISTINCT" } else { "WHERE filter" },
                    span,
                ),
            );
        }
        let mut aggregate = user_defined_aggregate(function, matched, &context);
        aggregate.where_expr = where_expr;
        attach_call_hints(r::Expr::AggregateFunctionCall(aggregate), context.hint_list)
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
        self.match_recognize.note_hoisted_aggregate(span);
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
        function: BuiltinFunction,
        span: Span,
    ) -> Option<r::Expr> {
        let agg = self.aggregation.as_mut()?;
        if function != BuiltinFunction::Grouping || !agg.has_group_by {
            return None;
        }
        let id = agg.resolved_calls.get(&span)?.id;
        let mut calls = agg.aggregate_list.iter();
        let at = calls
            .position(|computed| computed.column.id == id)
            .expect("a provisional GROUPING call is in aggregate_list");
        agg.aggregate_ids.remove(&id);
        Some(grouping_argument(agg.aggregate_list.remove(at).expr))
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
            with_expression_columns_forbidden_below: self.with_expression_columns.len(),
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

    fn reject_aggregation_nested_in_aggregate_arguments(
        &self,
        before: ResolvedCallCounts,
        span: Span,
    ) -> Result<()> {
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

fn grouping_argument(call: r::Expr) -> r::Expr {
    let r::Expr::AggregateFunctionCall(mut call) = call else {
        unreachable!("GROUPING resolves through the aggregate signature table");
    };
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

/// What an aggregate call has besides its function and arguments, and where it resolves.
pub(super) struct CallContext<'a> {
    modifiers: &'a ast::CallModifiers,
    pub(super) distinct: bool,
    span: Span,
    error_mode: r::ErrorMode,
    hint_list: Vec<r::ResolvedOption>,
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
struct AggregateModifiers {
    where_expr: Option<Box<r::Expr>>,
    having_modifier: Option<Box<r::AggregateHavingModifier>>,
    /// The HAVING clause after a multi-level aggregate's GROUP BY modifier.
    having_expr: Option<Box<r::Expr>>,
    order_by_item_list: Vec<r::OrderByItem>,
    limit: Option<Box<r::Expr>>,
}

impl AggregateModifiers {
    fn attach(self, aggregate: &mut r::AggregateCall, multi_level: bool) {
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

/// A user-defined aggregate call without modifiers.
fn user_defined_aggregate(
    function: Arc<dyn UserDefinedFunction>,
    matched: UserDefinedMatch,
    context: &CallContext<'_>,
) -> Box<r::AggregateCall> {
    Box::new(r::AggregateCall {
        hint_list: Vec::new(),
        function: Function::UserDefined(function),
        alias: None,
        args: matched.args,
        collation_list: Default::default(),
        distinct: context.distinct,
        null_handling: null_handling_modifier(context.modifiers.null_handling),
        where_expr: None,
        having_modifier: None,
        multi_level: None,
        order_by_item_list: Box::default(),
        limit: None,
        ty: matched.ty,
        error_mode: context.error_mode,
        signature: matched.signature,
    })
}

fn inliner_cannot_inline(name: &str, modifier: &str, span: Span) -> Error {
    Error::invalid_clause(
        Some(span),
        format!(
            "SQL function inliner cannot inline aggregate function {name} with {modifier} \
             modifier"
        ),
    )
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

/// A builtin aggregate call as it resolves under the statement's privacy mode.
#[derive(Clone, Copy)]
struct BuiltinAggregate<'a> {
    function: BuiltinFunction,
    /// The name the call is matched and reported by.
    name: &'a str,
    args: CallArguments<'a>,
    privacy_mode: Option<PrivacyMode>,
    /// Whether `function` is the differential-privacy form of the function called.
    is_differential_privacy_variant: bool,
}

impl<'a> BuiltinAggregate<'a> {
    fn under_privacy_mode(
        function: BuiltinFunction,
        name: &'a str,
        args: CallArguments<'a>,
        distinct: bool,
        span: Span,
        privacy_mode: Option<PrivacyMode>,
    ) -> Result<Self> {
        let differential_privacy = privacy_mode == Some(PrivacyMode::DifferentialPrivacy);
        let (function, name, args, is_differential_privacy_variant) = if differential_privacy
            && counted_aggregate(function, args) == BuiltinFunction::InternalCountStar
        {
            let count_star = BuiltinFunction::InternalDifferentialPrivacyCountStar;
            (count_star, count_star.name(), args.without_first(), true)
        } else {
            let (rewritten, name, args) =
                special_args::count_star_rewrite(name, args, distinct, span)?;
            let function = rewritten.unwrap_or(function);
            let variant = if differential_privacy {
                differential_privacy_function(function, span)?
            } else {
                None
            };
            match variant {
                Some(variant) => (variant, variant.name(), args, true),
                None => (function, name, args, false),
            }
        };
        if let Some(mode) = privacy_mode
            && function == BuiltinFunction::Grouping
        {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!(
                    "GROUPING function is not supported in {} queries",
                    mode.sentence_label().to_lower(),
                ),
            ));
        }
        Ok(BuiltinAggregate {
            function,
            name,
            args,
            privacy_mode,
            is_differential_privacy_variant,
        })
    }
}

fn unsupported_in_differential_privacy(
    name: &str,
    modifiers: &ast::CallModifiers,
    at: Span,
) -> Error {
    Error::invalid_clause_argument(
        Some(at),
        match grouping_or_filter_modifier(modifiers) {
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
