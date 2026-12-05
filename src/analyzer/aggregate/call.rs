use super::*;
use crate::analyzer::expr::WrittenArguments;
use crate::analyzer::expr::call::{UserDefinedMatch, WrittenCall, attach_call_hints};
use crate::analyzer::expr::special_args;
use crate::function::{Function, UserDefinedFunction};

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_aggregate_call(
        &mut self,
        function: BuiltinFunction,
        call: WrittenCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (name, span, modifiers) = (call.name, call.span, call.modifiers);
        if self.expr_context.is_graph_measure {
            let context = self.graph_measure.as_ref().expect("measure context");
            if context.aggregate_depth != 0 {
                return Err(Error::unsupported("nested aggregates in a graph measure"));
            }
            if modifiers.is_some() {
                return Err(Error::unsupported("aggregate modifiers in a graph measure"));
            }
        }
        if let Some(replayed) = self.replay_pending_grouping_call(function, span)? {
            return Ok(replayed);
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
        if self.expr_context.horizontal_aggregation
            != super::super::HorizontalAggregationContext::Forbidden
        {
            return self.resolve_horizontal_aggregate(span, scope, modifiers, |analyzer| {
                analyzer.resolve_aggregate_call_unhoisted(function, call, scope, false, None)
            });
        }
        let group_by = modifiers.and_then(|modifiers| modifiers.group_by.as_ref());
        let mut saved = None;
        let mut match_recognize_depth = None;
        if let Some(group_by) = group_by {
            self.validate_aggregate_group_by(group_by, modifiers, function, span)?;
            match_recognize_depth = self.match_recognize.enter_aggregate_arguments();
            let pre_scope = self
                .aggregation
                .as_ref()
                .map_or_else(|| Rc::new(scope.clone()), |agg| Rc::clone(&agg.pre_scope));
            let inherited = self
                .aggregation
                .as_ref()
                .filter(|agg| agg.grouping_set_list.is_empty())
                .map_or_default(|agg| {
                    agg.group_by_list
                        .iter()
                        .map(|cc| cc.expr.clone())
                        .collect::<Vec<_>>()
                });
            let in_a_pivot = self
                .aggregation
                .as_ref()
                .is_some_and(|parent| parent.output == AggregationOutput::Pivot);
            let privacy_mode = self.privacy_mode();
            let mut local = Aggregation::new(Rc::clone(&pre_scope), privacy_mode, Vec::new());
            local.is_multi_level = true;
            if in_a_pivot {
                local.output = AggregationOutput::Pivot;
            }
            saved = self.aggregation.replace(local);
            for expr in inherited {
                if field_path_fingerprint(&expr).is_some()
                    && !r::visit::Node::Expr(&expr).descendants().any(|node| {
                        matches!(
                            node.as_expr(),
                            Some(r::Expr::ColumnRef {
                                is_correlated: true,
                                ..
                            })
                        )
                    })
                {
                    self.add_aggregate_group_key(expr);
                } else {
                    self.new_column_for_expr("$group_by_list", "$groupbymod", &expr);
                }
            }
            let resolution = self.resolve_aggregate_group_by(group_by, &pre_scope);
            if let Err(error) = resolution {
                self.aggregation = saved;
                self.match_recognize
                    .leave_aggregate_arguments(match_recognize_depth);
                return Err(error);
            }
        }
        let result = self.resolve_aggregate_call_unhoisted(
            function,
            call,
            scope,
            group_by.is_some(),
            match_recognize_order,
        );
        self.match_recognize
            .leave_aggregate_arguments(match_recognize_depth);
        let call = if group_by.is_some() {
            let local = self
                .aggregation
                .take()
                .expect("multi-level aggregate state");
            self.aggregation = saved;
            let mut call = result?;
            let r::Expr::AggregateFunctionCall(aggregate) = &mut call else {
                unreachable!("multi-level GROUPING is rejected before resolving arguments");
            };
            let grouping = aggregate
                .multi_level
                .as_mut()
                .expect("multi-level aggregate grouping");
            grouping.group_by_list = local.group_by_list;
            grouping.hint_list = local.hints;
            grouping.aggregate_list = local.aggregate_list;
            if let Some(parent) = self.aggregation.as_mut() {
                parent.pre_aggregate_list.extend(local.pre_aggregate_list);
            }
            call
        } else {
            result?
        };
        if matches!(call, r::Expr::AggregateFunctionCall(_)) {
            self.hoist_aggregate_call(call, span)
        } else {
            Ok(call)
        }
    }

    fn resolve_aggregate_call_unhoisted(
        &mut self,
        function: BuiltinFunction,
        call: WrittenCall<'_>,
        scope: &Scope,
        multi_level: bool,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let WrittenCall {
            name,
            args,
            distinct,
            span,
            error_mode,
            modifiers,
            hint_list,
            ..
        } = call;
        let input = args.input();
        let aggregate = BuiltinAggregate::under_privacy_mode(
            function,
            name,
            args,
            distinct,
            span,
            self.privacy_mode(),
        )?;
        let pre_scope = self.aggregation.as_ref().map(|a| Rc::clone(&a.pre_scope));
        let site = AggregateCallSite {
            modifiers: modifiers.unwrap_or(&NO_MODIFIERS),
            distinct,
            span,
            error_mode,
            hint_list,
            scope: pre_scope.as_deref().unwrap_or(scope),
            multi_level,
            before: self.resolved_call_counts(),
        };
        let resolved_args = self.in_aggregate_level(multi_level, |analyzer| {
            aggregate
                .args
                .iter()
                .map(|a| analyzer.resolve_expr(special_args::argument_value(a), site.scope))
                .collect::<Result<Vec<_>>>()
        })?;
        let mut call = self.match_builtin_aggregate(&aggregate, input, resolved_args, &site)?;
        let modifiers = self.resolve_aggregate_modifiers(
            ModifiedAggregate::Builtin(aggregate.function),
            &mut call,
            &site,
        )?;
        self.finish_builtin_aggregate_call(&aggregate, call, modifiers, site, match_recognize_order)
    }

    /// Matches a builtin aggregate's resolved arguments against its signatures,
    /// then refuses what the matched call decides before any modifier resolves.
    fn match_builtin_aggregate(
        &mut self,
        aggregate: &BuiltinAggregate<'_>,
        input: functions::CallInput<'static>,
        resolved_args: Vec<r::Expr>,
        site: &AggregateCallSite<'_>,
    ) -> Result<r::Expr> {
        let BuiltinAggregate {
            function,
            name,
            args,
            ..
        } = *aggregate;
        let span = site.span;
        let arg_spans: Vec<_> = args.iter().map(|arg| Some(arg.span())).collect();
        functions::reject_measure_arguments(
            Some(function),
            &resolved_args,
            &|index| arg_spans.get(index).copied().flatten(),
            span,
        )?;
        let binding = special_args::bind_call_arguments(function, args)?;
        if site.multi_level {
            self.reject_nested_grouping(span)?;
        }
        let functions::BoundCall {
            args: resolved_args,
            spans: arg_spans,
            named,
        } = functions::BoundCall {
            args: resolved_args,
            spans: arg_spans,
            named: None,
        }
        .bind(binding, function, name, args, span, input)?;
        let input = input.with_named_opt(&named);
        let call = functions::resolve_aggregate_call(
            functions::Call {
                function,
                written_name: name,
                args: resolved_args,
                arg_span: &|index| arg_spans.get(index).copied().flatten(),
                span,
                env: self.fold_env(),
                input,
            },
            site.distinct,
            site.error_mode,
        )?;
        self.facts.resolves_measure_aggregate |= function == BuiltinFunction::Agg;

        let has_analytic_argument = self.num_analytic_functions() > site.before.analytic;
        if !self.expr_context.allows_aggregation && !has_analytic_argument {
            return Err(Error::aggregate_or_analytic_not_allowed(
                Some(span),
                format!(
                    "Aggregate function {} not allowed in {}",
                    function.sql_name(),
                    self.expr_context.refusing_clause()
                ),
            ));
        }
        if site.distinct && !function.supports_distinct_modifier() {
            return Err(builtin_modifier_in_arguments(function, "DISTINCT", span));
        }
        if site.distinct
            && let Some(aggregate) = call.as_aggregate_call()
        {
            reject_ungroupable_distinct_argument(
                &aggregate.args,
                DistinctSubject::Aggregate,
                span,
            )?;
        }
        if let Some(where_clause) = &site.modifiers.where_clause
            && (aggregate.is_differential_privacy_variant || !function.supports_where_modifier())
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

    /// Refuses what a builtin aggregate's modifiers decide together with the
    /// call, then attaches them; a GROUPING call under a GROUP BY becomes its
    /// grouping column instead.
    fn finish_builtin_aggregate_call(
        &mut self,
        aggregate: &BuiltinAggregate<'_>,
        mut call: r::Expr,
        mut modifiers: AggregateModifiers,
        site: AggregateCallSite<'_>,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let function = aggregate.function;
        let span = site.span;
        let null_handling = null_handling_modifier(site.modifiers.null_handling);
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
            && self
                .aggregation
                .as_ref()
                .is_some_and(|agg| agg.output == AggregationOutput::GraphReturn)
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
            let r::Expr::AggregateFunctionCall(aggregate) = call else {
                unreachable!("GROUPING resolves through the aggregate signature table");
            };
            return self.finish_grouping_call(
                span,
                aggregate
                    .args
                    .into_iter()
                    .next()
                    .expect("GROUPING's signature requires one argument"),
            );
        }
        if let r::Expr::AggregateFunctionCall(resolved) = &mut call {
            resolved.null_handling = null_handling;
            if let Some(column) = match_recognize_order {
                modifiers
                    .order_by_item_list
                    .push(crate::analyzer::order_by_item(
                        r::KeyColumnRef::local(column),
                        false,
                        r::NullOrderMode::Unspecified,
                    ));
            }
            modifiers.attach(resolved, site.multi_level);
        }

        if aggregate.privacy_mode == Some(PrivacyMode::DifferentialPrivacy)
            && !aggregate.is_differential_privacy_variant
        {
            self.collected_rejections.note_error(
                RejectionPriority::DifferentialPrivacyFunction,
                unsupported_in_differential_privacy(aggregate.name, site.modifiers, span),
            );
        }
        attach_call_hints(call, site.hint_list)
    }

    /// Resolves the modifiers written inside an aggregate call's parentheses
    /// in the order their refusals take precedence, then refuses aggregate and
    /// analytic calls nested in the call unless it is multi-level.
    fn resolve_aggregate_modifiers(
        &mut self,
        subject: ModifiedAggregate<'_>,
        call: &mut r::Expr,
        site: &AggregateCallSite<'_>,
    ) -> Result<AggregateModifiers> {
        let (modifiers, scope) = (site.modifiers, site.scope);
        let where_expr = modifiers
            .where_clause
            .as_ref()
            .map(|where_clause| {
                self.in_aggregate_arguments(|analyzer| {
                    analyzer.resolve_aggregate_where_modifier(where_clause, scope)
                })
            })
            .transpose()?;
        self.reject_threshold_aggregate_modifiers(modifiers, site.span)?;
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
        if let ModifiedAggregate::Builtin(function) = subject
            && self.expr_context.horizontal_aggregation
                == super::super::HorizontalAggregationContext::InAggregate
            && modifiers.order_by.is_none()
            && site.distinct
            && function.supports_order_by_arguments()
        {
            return Err(Error::invalid_clause_argument(
                Some(site.span),
                "Horizontal aggregates are implicitly ordered by the underlying array order unless an explicit ORDER BY is specified. An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function",
            ));
        }
        let order_by_item_list = match &modifiers.order_by {
            Some(order_by) => self.resolve_aggregate_order_by(
                subject,
                order_by,
                call,
                site.distinct,
                scope,
                site.multi_level,
            )?,
            None => Vec::new(),
        };
        let limit = modifiers
            .limit_offset
            .as_ref()
            .map(|limit_offset| self.resolve_aggregate_limit(subject, limit_offset))
            .transpose()?;
        if !site.multi_level {
            self.reject_aggregation_nested_in_aggregate_arguments(site.before, site.span)?;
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
        call: WrittenCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let (span, modifiers) = (call.span, call.modifiers);
        if self.expr_context.horizontal_aggregation
            != super::super::HorizontalAggregationContext::Forbidden
        {
            return self.resolve_horizontal_aggregate(span, scope, modifiers, |analyzer| {
                analyzer.resolve_user_defined_aggregate_call_unhoisted(function, call, scope)
            });
        }
        let call = self.resolve_user_defined_aggregate_call_unhoisted(function, call, scope)?;
        if matches!(call, r::Expr::AggregateFunctionCall(_)) {
            self.hoist_aggregate_call(call, span)
        } else {
            Ok(call)
        }
    }

    fn resolve_user_defined_aggregate_call_unhoisted(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        call: WrittenCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let WrittenCall {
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

        let pre_scope = self.aggregation.as_ref().map(|a| Rc::clone(&a.pre_scope));
        let site = AggregateCallSite {
            modifiers,
            distinct,
            span,
            error_mode,
            hint_list,
            scope: pre_scope.as_deref().unwrap_or(scope),
            multi_level: false,
            before: self.resolved_call_counts(),
        };
        let resolved_args = self.in_aggregate_arguments(|analyzer| {
            args.iter()
                .map(|a| analyzer.resolve_expr(special_args::argument_value(a), site.scope))
                .collect::<Result<Vec<_>>>()
        })?;
        let name = function.name_path().join(".");
        let matched =
            self.match_user_defined_aggregate(&function, &name, args, resolved_args, span)?;
        match function.catalog_function_options() {
            Some(options) => self.finish_catalog_aggregate_call(function, options, matched, site),
            None => self.finish_inlined_aggregate_call(function, &name, matched, site),
        }
    }

    /// Matches a user-defined aggregate's resolved arguments against its
    /// signature and refuses arguments its definition does not accept.
    fn match_user_defined_aggregate(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        name: &str,
        args: WrittenArguments<'_>,
        resolved_args: Vec<r::Expr>,
        span: Span,
    ) -> Result<UserDefinedMatch> {
        let arg_spans: Vec<_> = args.iter().map(ast::Expr::span).collect();
        functions::reject_measure_arguments(
            None,
            &resolved_args,
            &|index| arg_spans.get(index).copied(),
            span,
        )?;
        if resolved_args.iter().any(|arg| arg.ty().contains_measure()) {
            return Err(Error::unsupported(
                "user-defined aggregate function arguments containing graph measures",
            ));
        }
        let written = special_args::written_names(args);
        let matched = self.match_user_defined_call(function, resolved_args, &written, span)?;
        for (index, arg) in matched.args.iter().enumerate() {
            let at = matched.written_at[index];
            let argument_span = arg_spans[at];
            if matched.not_aggregate_at.contains(&index)
                && !matches!(
                    functions::remove_wrapping_casts(arg),
                    r::Expr::Literal { .. } | r::Expr::Parameter { .. }
                )
            {
                let label = if written[at].is_some() {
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
                    self.expr_context.refusing_clause()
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
        site: AggregateCallSite<'_>,
    ) -> Result<r::Expr> {
        if site.distinct {
            reject_ungroupable_distinct_argument(
                &matched.args,
                DistinctSubject::Aggregate,
                site.span,
            )?;
        }
        let mut call = r::Expr::AggregateFunctionCall(user_defined_aggregate(
            Arc::clone(&function),
            matched,
            &site,
        ));
        let subject = ModifiedAggregate::Catalog {
            function: function.as_ref(),
            options,
        };
        let modifiers = self.resolve_aggregate_modifiers(subject, &mut call, &site)?;
        if site.modifiers.null_handling.is_some()
            && !options.window.is_some_and(|window| window.null_handling)
        {
            return Err(Error::invalid_clause(
                Some(site.span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {}",
                    function.sql_name()
                ),
            ));
        }
        if let r::Expr::AggregateFunctionCall(aggregate) = &mut call {
            modifiers.attach(aggregate, false);
        }
        attach_call_hints(call, site.hint_list)
    }

    /// Finishes a SQL aggregate the inliner expands, which takes no modifier
    /// but WHERE, and DISTINCT only alongside one.
    fn finish_inlined_aggregate_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        name: &str,
        matched: UserDefinedMatch,
        site: AggregateCallSite<'_>,
    ) -> Result<r::Expr> {
        let AggregateCallSite {
            modifiers,
            distinct,
            span,
            ..
        } = site;
        if site.error_mode == r::ErrorMode::SafeErrorMode {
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
                    analyzer.resolve_aggregate_where_modifier(where_clause, site.scope)
                })
            })
            .transpose()?;
        self.reject_aggregation_nested_in_aggregate_arguments(site.before, span)?;
        if where_expr.is_some() {
            self.collected_rejections.note_error(
                RejectionPriority::AggregateWhereInlining,
                inliner_cannot_inline(
                    name,
                    if distinct { "DISTINCT" } else { "WHERE filter" },
                    span,
                ),
            );
        }
        let mut aggregate = user_defined_aggregate(function, matched, &site);
        aggregate.where_expr = where_expr;
        attach_call_hints(r::Expr::AggregateFunctionCall(aggregate), site.hint_list)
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

    pub(in crate::analyzer) fn hoist_aggregate_call(
        &mut self,
        call: r::Expr,
        span: Span,
    ) -> Result<r::Expr> {
        if self.expr_context.is_graph_measure {
            return Ok(call);
        }
        let Some(agg) = self.aggregation.as_ref() else {
            return Err(Error::unsupported(
                "aggregate function call outside a SELECT (no aggregation context)",
            ));
        };
        let ordinal = agg.aggregate_list.len() + 1;
        let alias = self
            .expr_context
            .column_alias_for_top_level(span, || format!("$agg{ordinal}"));
        let column = self.new_column_for_expr(
            self.aggregation_column_producer(AGGREGATE_PRODUCER),
            alias,
            &call,
        );
        self.match_recognize.note_hoisted_aggregate(span);
        let agg = self
            .aggregation
            .as_mut()
            .expect("checked above, and nothing since could have cleared it");
        agg.has_aggregation = true;
        agg.resolved_calls.push((span, column.clone()));
        agg.aggregate_list.push(r::ComputedColumn {
            column: column.clone(),
            expr: call,
        });
        Ok(r::Expr::local_column_ref(column))
    }

    fn replay_pending_grouping_call(
        &mut self,
        function: BuiltinFunction,
        span: Span,
    ) -> Result<Option<r::Expr>> {
        if function != BuiltinFunction::Grouping {
            return Ok(None);
        }
        let pending = self.aggregation.as_ref().and_then(|agg| {
            let column = agg.resolved_call_at(span)?.clone();
            agg.has_group_by.then_some(column)
        });
        let Some(pending) = pending else {
            return Ok(None);
        };
        let arg = {
            let agg = self
                .aggregation
                .as_mut()
                .expect("the pending call belongs to this aggregation");
            let at = agg
                .aggregate_list
                .iter()
                .position(|cc| cc.column.id == pending.id)
                .expect("a provisional GROUPING call is in aggregate_list");
            let computed = agg.aggregate_list.remove(at);
            let r::Expr::AggregateFunctionCall(aggregate) = computed.expr else {
                unreachable!("GROUPING initially resolves as an aggregate call");
            };
            aggregate
                .args
                .into_iter()
                .next()
                .expect("GROUPING's signature requires one argument")
        };
        self.finish_grouping_call(span, arg).map(Some)
    }

    fn finish_grouping_call(&mut self, span: Span, argument: r::Expr) -> Result<r::Expr> {
        let group_by_column = self.aggregation.as_ref().and_then(|agg| {
            agg.expression_key(&argument)
                .or_else(|| agg.written_expression_key(&argument))
                .cloned()
        });
        let Some(group_by_column) = group_by_column else {
            return Err(Error::invalid_clause_argument(
                Some(span),
                GROUPING_NEEDS_A_GROUP_BY_KEY,
            ));
        };
        let ordinal = self
            .aggregation
            .as_ref()
            .expect("GROUPING resolves only inside a SELECT aggregation")
            .grouping_call_list
            .len()
            + 1;
        let output_column = self.new_column(
            "$grouping_call",
            format!("$grouping_call{ordinal}"),
            Type::Int64,
        );
        let agg = self
            .aggregation
            .as_mut()
            .expect("GROUPING resolves only inside a SELECT aggregation");
        agg.grouping_call_list.push(r::GroupingCall {
            group_by_column,
            output_column: output_column.clone(),
        });
        if let Some((_, column)) = agg.resolved_calls.iter_mut().find(|(at, _)| *at == span) {
            *column = output_column.clone();
        } else {
            agg.resolved_calls.push((span, output_column.clone()));
        }
        Ok(r::Expr::local_column_ref(output_column))
    }

    pub(super) fn in_aggregate_arguments<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let context = ExprContext {
            clause: self.expr_context.clause,
            is_pipe_aggregate: self.expr_context.is_pipe_aggregate,
            allows_aggregation: self.expr_context.allows_aggregation,
            is_graph_measure: self.expr_context.is_graph_measure,
            horizontal_aggregation: self.expr_context.horizontal_aggregation,
            analytic: match self.expr_context.analytic {
                AnalyticContext::Forbidden => AnalyticContext::Forbidden,
                _ => AnalyticContext::Allowed,
            },
            post_group_by: self.expr_context.is_post_distinct,
            is_post_distinct: self.expr_context.is_post_distinct,
            with_expression_columns_forbidden_below: self.with_expression_columns.len(),
            ..ExprContext::default()
        };
        let match_recognize_depth = self.match_recognize.enter_aggregate_arguments();
        if self.expr_context.is_graph_measure {
            self.graph_measure
                .as_mut()
                .expect("measure context")
                .aggregate_depth += 1;
        }
        let resolved = self.in_context(context, f);
        if self.expr_context.is_graph_measure {
            self.graph_measure
                .as_mut()
                .expect("measure context")
                .aggregate_depth -= 1;
        }
        self.match_recognize
            .leave_aggregate_arguments(match_recognize_depth);
        resolved
    }

    fn reject_aggregation_nested_in_aggregate_arguments(
        &self,
        before: ResolvedCallCounts,
        span: Span,
    ) -> Result<()> {
        self.reject_multi_level_aggregation(before.aggregates, span)?;
        if self.num_analytic_functions() > before.analytic {
            return Err(Error::invalid_clause(
                Some(span),
                "Analytic functions cannot be arguments to aggregate functions",
            ));
        }
        Ok(())
    }
}

/// The modifiers of a call written without any.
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

/// The parts of a written aggregate call, besides its function and arguments,
/// that resolving its modifiers and finishing it read.
struct AggregateCallSite<'a> {
    modifiers: &'a ast::CallModifiers,
    distinct: bool,
    span: Span,
    error_mode: r::ErrorMode,
    hint_list: Vec<r::ResolvedOption>,
    /// The scope the arguments and modifiers resolve in.
    scope: &'a Scope,
    multi_level: bool,
    /// The calls resolved before the arguments, to refuse calls nested in the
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
    site: &AggregateCallSite<'_>,
) -> Box<r::AggregateCall> {
    Box::new(r::AggregateCall {
        hint_list: Vec::new(),
        function: Function::UserDefined(function),
        written_alias: r::WrittenAlias::Canonical,
        args: matched.args,
        collation_list: Default::default(),
        distinct: site.distinct,
        null_handling: null_handling_modifier(site.modifiers.null_handling),
        where_expr: None,
        having_modifier: None,
        multi_level: None,
        order_by_item_list: Box::default(),
        limit: None,
        ty: matched.ty,
        error_mode: site.error_mode,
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

pub(in crate::analyzer) enum DifferentialPrivacyVariant {
    Registered(BuiltinFunction),
    Unregistered,
}

pub(in crate::analyzer) fn differential_privacy_variant(
    function: BuiltinFunction,
) -> Option<DifferentialPrivacyVariant> {
    use BuiltinFunction as B;
    use DifferentialPrivacyVariant::{Registered, Unregistered};
    match function {
        B::Count => Some(Registered(B::InternalDifferentialPrivacyCount)),
        B::Sum => Some(Registered(B::InternalDifferentialPrivacySum)),
        B::Avg => Some(Registered(B::InternalDifferentialPrivacyAvg)),
        B::PercentileCont => Some(Registered(B::InternalDifferentialPrivacyPercentileCont)),
        B::VarPop | B::StddevPop | B::ApproxQuantiles | B::ApproxCountDistinct => {
            Some(Unregistered)
        }
        _ => None,
    }
}

/// A builtin aggregate call as it resolves under the statement's privacy mode.
#[derive(Clone, Copy)]
struct BuiltinAggregate<'a> {
    function: BuiltinFunction,
    /// The name the call is matched and refused by.
    name: &'a str,
    args: WrittenArguments<'a>,
    privacy_mode: Option<PrivacyMode>,
    /// Whether `function` is the differential-privacy variant of the
    /// aggregate written.
    is_differential_privacy_variant: bool,
}

impl<'a> BuiltinAggregate<'a> {
    fn under_privacy_mode(
        function: BuiltinFunction,
        name: &'a str,
        args: WrittenArguments<'a>,
        distinct: bool,
        span: Span,
        privacy_mode: Option<PrivacyMode>,
    ) -> Result<Self> {
        let differential_privacy = privacy_mode == Some(PrivacyMode::DifferentialPrivacy);
        let (function, name, args, is_differential_privacy_variant) = if differential_privacy
            && function == BuiltinFunction::Count
            && args
                .first()
                .is_some_and(|arg| matches!(arg, ast::Expr::Star { .. }))
        {
            let count_star = BuiltinFunction::InternalDifferentialPrivacyCountStar;
            (count_star, count_star.name(), args.after(1), true)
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
                    mode.sentence_label().to_ascii_lowercase(),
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

fn differential_privacy_function(
    function: BuiltinFunction,
    at: Span,
) -> Result<Option<BuiltinFunction>> {
    match differential_privacy_variant(function) {
        Some(DifferentialPrivacyVariant::Registered(variant)) => Ok(Some(variant)),
        Some(DifferentialPrivacyVariant::Unregistered) => Err(Error::name_not_found(
            Some(at),
            unregistered_variant(function),
        )),
        None => Ok(None),
    }
}

fn unregistered_variant(function: BuiltinFunction) -> String {
    format!(
        "Function not found: `$differential_privacy_{}`",
        function.name()
    )
}

/// Whether `sentence` is the error message for an aggregate BigQuery has no
/// differential privacy form of, such as `VAR_POP` in a `SELECT WITH DIFFERENTIAL_PRIVACY` query.
pub fn is_unregistered_differential_privacy_function(sentence: &str) -> bool {
    BuiltinFunction::ALL.iter().any(|&function| {
        matches!(
            differential_privacy_variant(function),
            Some(DifferentialPrivacyVariant::Unregistered)
        ) && sentence == unregistered_variant(function)
    })
}

fn unsupported_in_differential_privacy(
    name: &str,
    modifiers: &ast::CallModifiers,
    at: Span,
) -> Error {
    let modifier = if modifiers.group_by.is_some() {
        Some("GROUP BY")
    } else if modifiers.where_clause.is_some() {
        Some("WHERE filter")
    } else {
        None
    };
    Error::invalid_clause_argument(
        Some(at),
        match modifier {
            Some(modifier) => format!(
                "Differential Privacy Aggregation does not support aggregate functions with \
                 {modifier} modifiers"
            ),
            None => format!(
                "Unsupported function in DIFFERENTIAL_PRIVACY clause: {}",
                crate::function::bare_function_name(name).to_ascii_uppercase()
            ),
        },
    )
}
