use super::*;
use crate::analyzer::expr::call::attach_call_hints;
use crate::analyzer::expr::{WrittenArguments, special_args};

impl Analyzer<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "the parsed aggregate call and its resolution context"
    )]
    pub(in crate::analyzer) fn resolve_aggregate_call(
        &mut self,
        function: BuiltinFunction,
        name: &str,
        args: WrittenArguments<'_>,
        distinct: bool,
        span: Span,
        error_mode: r::ErrorMode,
        scope: &Scope,
        modifiers: Option<&ast::CallModifiers>,
        input: functions::CallInput,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<r::Expr> {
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
        self.begin_a_match_recognize_aggregate_call();
        let match_recognize_order = if function.orders_by_match_row_number() {
            Some(self.match_recognize_first_last_order(name, span)?)
        } else {
            None
        };
        for arg in args.iter() {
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
                analyzer.resolve_aggregate_call_unhoisted(
                    function, name, args, distinct, span, error_mode, scope, modifiers, input,
                    hint_list, false, None,
                )
            });
        }
        let group_by = modifiers.and_then(|modifiers| modifiers.group_by.as_ref());
        let mut saved = None;
        let mut match_recognize_depth = None;
        if let Some(group_by) = group_by {
            self.validate_aggregate_group_by(group_by, modifiers, function, span)?;
            match_recognize_depth = self.enter_match_recognize_aggregate_arguments();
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
                self.leave_match_recognize_aggregate_arguments(match_recognize_depth);
                return Err(error);
            }
        }
        let result = self.resolve_aggregate_call_unhoisted(
            function,
            name,
            args,
            distinct,
            span,
            error_mode,
            scope,
            modifiers,
            input,
            hint_list,
            group_by.is_some(),
            match_recognize_order,
        );
        self.leave_match_recognize_aggregate_arguments(match_recognize_depth);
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

    #[expect(
        clippy::too_many_arguments,
        reason = "the written call's own parts (name, arguments, DISTINCT, the SAFE. prefix, \
                  the modifier tail), the two pieces of context upstream's \
                  ExprResolutionInfo carries, and the MATCH_RECOGNIZE ordering column the \
                  caller claims before any argument is read — bundling them would name a shape \
                  nothing else has"
    )]
    fn resolve_aggregate_call_unhoisted(
        &mut self,
        function: BuiltinFunction,
        name: &str,
        args: WrittenArguments<'_>,
        distinct: bool,
        span: Span,
        error_mode: r::ErrorMode,
        scope: &Scope,
        modifiers: Option<&ast::CallModifiers>,
        input: functions::CallInput,
        hint_list: Vec<r::ResolvedOption>,
        multi_level: bool,
        match_recognize_order: Option<r::ResolvedColumn>,
    ) -> Result<r::Expr> {
        let privacy_mode = self.privacy_mode();
        let (function, name, args, dp_mode) = if privacy_mode
            == Some(PrivacyMode::DifferentialPrivacy)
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
            let dp = if privacy_mode == Some(PrivacyMode::DifferentialPrivacy) {
                differential_privacy_function(function, span)?
            } else {
                None
            };
            match dp {
                Some(dp) => (dp, dp.name(), args, true),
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

        let pre_scope = self.aggregation.as_ref().map(|a| Rc::clone(&a.pre_scope));
        let arg_scope: &Scope = pre_scope.as_deref().unwrap_or(scope);
        let before = self
            .aggregation
            .as_ref()
            .map_or(0, |agg| agg.aggregate_list.len());
        let analytic_before = self.num_analytic_functions();
        let binding = special_args::bind_call_arguments(function, args);
        let resolved_args = self.in_aggregate_level(multi_level, |analyzer| {
            args.iter()
                .map(|a| analyzer.resolve_expr(special_args::argument_value(a), arg_scope))
                .collect::<Result<Vec<_>>>()
        })?;
        let arg_spans: Vec<_> = args.iter().map(|arg| Some(arg.span())).collect();
        functions::reject_measure_arguments(
            Some(function),
            &resolved_args,
            &|index| arg_spans.get(index).copied().flatten(),
            span,
        )?;
        let binding = binding?;
        if multi_level {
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
        let mut call = functions::resolve_aggregate_call(
            function,
            name,
            resolved_args,
            &arg_spans,
            distinct,
            span,
            error_mode,
            self.fold_env(),
            input,
        )?;
        self.resolves_the_measure_aggregate |= function == BuiltinFunction::Agg;

        let has_analytic_argument = self.num_analytic_functions() > analytic_before;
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
        if distinct && !function.supports_distinct_modifier() {
            return Err(builtin_modifier_in_arguments(function, "DISTINCT", span));
        }
        if distinct && let Some(aggregate) = call.as_aggregate_call() {
            reject_ungroupable_distinct_argument(
                &aggregate.args,
                DistinctSubject::Aggregate,
                span,
            )?;
        }

        let no_modifiers = ast::CallModifiers::default();
        let modifiers = modifiers.unwrap_or(&no_modifiers);
        let where_expr = if let Some(where_clause) = &modifiers.where_clause {
            if dp_mode || !function.supports_where_modifier() {
                let label = if dp_mode {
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
            Some(self.in_aggregate_arguments(|analyzer| {
                analyzer.resolve_aggregate_where_modifier(where_clause, arg_scope)
            })?)
        } else {
            None
        };
        self.reject_threshold_aggregate_modifiers(modifiers, span)?;
        let having_expr = modifiers.having.as_ref().map(|having| {
            let predicate = self.in_aggregate_level(true, |analyzer| {
                analyzer.resolve_expr(&having.expr, arg_scope)
            })?;
            if self.has_a_grouping_call() {
                return Err(Error::invalid_clause_argument(Some(having.expr.span()),
                    "GROUPING function not allowed in HAVING modifier of a multi-level aggregate."));
            }
            self.coerce_to_bool(predicate, "HAVING modifier", having.expr.span()).map(Box::new)
        }).transpose()?;

        let having_modifier = modifiers
            .having_modifier
            .as_ref()
            .map(|having| {
                self.resolve_aggregate_having_modifier(
                    ModifiedAggregate::Builtin(function),
                    having,
                    arg_scope,
                )
            })
            .transpose()?;

        if self.expr_context.horizontal_aggregation
            == super::super::HorizontalAggregationContext::InAggregate
            && modifiers.order_by.is_none()
            && distinct
            && function.supports_order_by_arguments()
        {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Horizontal aggregates are implicitly ordered by the underlying array order unless an explicit ORDER BY is specified. An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function",
            ));
        }
        let mut order_by_item_list = match &modifiers.order_by {
            Some(order_by) => self.resolve_aggregate_order_by(
                ModifiedAggregate::Builtin(function),
                order_by,
                &mut call,
                distinct,
                arg_scope,
                multi_level,
            )?,
            None => Vec::new(),
        };

        let limit = modifiers
            .limit_offset
            .as_ref()
            .map(|limit_offset| {
                self.resolve_aggregate_limit(ModifiedAggregate::Builtin(function), limit_offset)
            })
            .transpose()?;
        if !multi_level {
            self.reject_aggregation_nested_in_aggregate_arguments(before, analytic_before, span)?;
        }
        let null_handling = null_handling_modifier(modifiers.null_handling);
        if null_handling != r::NullHandlingModifier::DefaultNullHandling
            && !function.window().is_some_and(|window| window.null_handling)
        {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {}",
                    function.null_handling_error_name(name)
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
        if let r::Expr::AggregateFunctionCall(aggregate) = &mut call {
            aggregate.null_handling = null_handling;
            aggregate.where_expr = where_expr;
            aggregate.having_modifier = having_modifier;
            if let Some(column) = match_recognize_order {
                order_by_item_list.push(crate::analyzer::order_by_item(
                    r::KeyColumnRef::local(column),
                    false,
                    r::NullOrderMode::Unspecified,
                ));
            }
            aggregate.order_by_item_list = order_by_item_list.into_boxed_slice();
            aggregate.limit = limit;
            if multi_level {
                aggregate.multi_level = Some(Box::new(r::AggregateGrouping {
                    group_by_list: Vec::new(),
                    hint_list: Vec::new(),
                    aggregate_list: Vec::new(),
                    having_expr,
                }));
            }
        }

        if privacy_mode == Some(PrivacyMode::DifferentialPrivacy) && !dp_mode {
            self.collected_rejections.note_error(
                RejectionPriority::DifferentialPrivacyFunction,
                unsupported_in_differential_privacy(name, modifiers, span),
            );
        }
        attach_call_hints(call, hint_list)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the written call's own parts, as resolve_aggregate_call takes them; the two \
                  differ only in that a user-defined call has no builtin to dispatch on"
    )]
    pub(in crate::analyzer) fn resolve_user_defined_aggregate_call(
        &mut self,
        function: Arc<dyn crate::UserDefinedFunction>,
        args: WrittenArguments<'_>,
        distinct: bool,
        span: Span,
        error_mode: r::ErrorMode,
        scope: &Scope,
        modifiers: Option<&ast::CallModifiers>,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<r::Expr> {
        if self.expr_context.horizontal_aggregation
            != super::super::HorizontalAggregationContext::Forbidden
        {
            return self.resolve_horizontal_aggregate(span, scope, modifiers, |analyzer| {
                analyzer.resolve_user_defined_aggregate_call_unhoisted(
                    function, args, distinct, span, error_mode, scope, modifiers, hint_list,
                )
            });
        }
        let call = self.resolve_user_defined_aggregate_call_unhoisted(
            function, args, distinct, span, error_mode, scope, modifiers, hint_list,
        )?;
        if matches!(call, r::Expr::AggregateFunctionCall(_)) {
            self.hoist_aggregate_call(call, span)
        } else {
            Ok(call)
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the resolved user-defined aggregate call parts"
    )]
    fn resolve_user_defined_aggregate_call_unhoisted(
        &mut self,
        function: Arc<dyn crate::UserDefinedFunction>,
        args: WrittenArguments<'_>,
        distinct: bool,
        span: Span,
        error_mode: r::ErrorMode,
        scope: &Scope,
        modifiers: Option<&ast::CallModifiers>,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<r::Expr> {
        if modifiers.is_some_and(|modifiers| modifiers.group_by.is_some()) {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "GROUP BY modifiers are not yet supported on user-defined functions.",
            ));
        }
        let name = function.name_path().join(".");
        if let Some(hoisted) = self.already_hoisted_call(span) {
            return Ok(hoisted);
        }
        self.begin_a_match_recognize_aggregate_call();
        let no_modifiers = ast::CallModifiers::default();
        let modifiers = modifiers.unwrap_or(&no_modifiers);
        self.reject_threshold_aggregate_modifiers(modifiers, span)?;

        let before = self
            .aggregation
            .as_ref()
            .map_or(0, |agg| agg.aggregate_list.len());
        let analytic_before = self.num_analytic_functions();
        let pre_scope = self.aggregation.as_ref().map(|a| Rc::clone(&a.pre_scope));
        let arg_scope: &Scope = pre_scope.as_deref().unwrap_or(scope);
        let (resolved_args, arg_spans) = self.in_aggregate_arguments(|analyzer| {
            let resolved = args
                .iter()
                .map(|a| analyzer.resolve_expr(special_args::argument_value(a), arg_scope))
                .collect::<Result<Vec<_>>>()?;
            Ok((
                resolved,
                args.iter().map(ast::Expr::span).collect::<Vec<_>>(),
            ))
        })?;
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
        let matched = self.match_user_defined_call(&function, resolved_args, &written, span)?;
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
        if let Some(options) = function.catalog_function_options() {
            return self.finish_catalog_aggregate_call(
                function,
                options,
                matched,
                CatalogAggregateCall {
                    distinct,
                    span,
                    error_mode,
                    scope: arg_scope,
                    modifiers,
                    hint_list,
                    before,
                    analytic_before,
                },
            );
        }
        if error_mode == r::ErrorMode::SafeErrorMode {
            return Err(inliner_cannot_inline(&name, "SAFE mode", span));
        }
        if distinct && modifiers.where_clause.is_none() {
            return Err(inliner_cannot_inline(&name, "DISTINCT", span));
        }
        if modifiers.having_modifier.is_some() {
            return Err(inliner_cannot_inline(&name, "HAVING", span));
        }
        if let Some(order_by) = &modifiers.order_by {
            return Err(user_defined_modifier_in_arguments(
                &name,
                "ORDER BY",
                order_by.span,
            ));
        }
        if let Some(limit) = &modifiers.limit_offset {
            return Err(user_defined_modifier_in_arguments(
                &name, "LIMIT", limit.span,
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
                    analyzer.resolve_aggregate_where_modifier(where_clause, arg_scope)
                })
            })
            .transpose()?;
        self.reject_aggregation_nested_in_aggregate_arguments(before, analytic_before, span)?;
        if where_expr.is_some() {
            self.collected_rejections.note_error(
                RejectionPriority::AggregateWhereInlining,
                inliner_cannot_inline(
                    &function.name_path().join("."),
                    if distinct { "DISTINCT" } else { "WHERE filter" },
                    span,
                ),
            );
        }
        let call = r::Expr::AggregateFunctionCall(Box::new(r::AggregateCall {
            hint_list: Vec::new(),
            function: crate::Function::UserDefined(function),
            written_alias: r::WrittenAlias::Canonical,
            args: matched.args,
            collation_list: Default::default(),
            distinct,
            null_handling: r::NullHandlingModifier::DefaultNullHandling,
            where_expr,
            having_modifier: None,
            multi_level: None,
            order_by_item_list: Box::default(),
            limit: None,
            ty: matched.ty,
            error_mode,
            signature: matched.signature,
        }));
        let call = attach_call_hints(call, hint_list)?;
        Ok(call)
    }

    fn finish_catalog_aggregate_call(
        &mut self,
        function: Arc<dyn crate::UserDefinedFunction>,
        options: crate::CatalogFunctionOptions,
        matched: crate::analyzer::expr::call::UserDefinedMatch,
        call: CatalogAggregateCall<'_>,
    ) -> Result<r::Expr> {
        let CatalogAggregateCall {
            distinct,
            span,
            error_mode,
            scope,
            modifiers,
            hint_list,
            before,
            analytic_before,
        } = call;
        if distinct {
            reject_ungroupable_distinct_argument(&matched.args, DistinctSubject::Aggregate, span)?;
        }
        let subject = ModifiedAggregate::Catalog {
            function: function.as_ref(),
            options,
        };
        let where_expr = modifiers
            .where_clause
            .as_ref()
            .map(|where_clause| {
                self.in_aggregate_arguments(|analyzer| {
                    analyzer.resolve_aggregate_where_modifier(where_clause, scope)
                })
            })
            .transpose()?;
        let having_modifier = modifiers
            .having_modifier
            .as_ref()
            .map(|having| self.resolve_aggregate_having_modifier(subject, having, scope))
            .transpose()?;
        let mut call = r::Expr::AggregateFunctionCall(Box::new(r::AggregateCall {
            hint_list: Vec::new(),
            function: crate::Function::UserDefined(Arc::clone(&function)),
            written_alias: r::WrittenAlias::Canonical,
            args: matched.args,
            collation_list: Default::default(),
            distinct,
            null_handling: null_handling_modifier(modifiers.null_handling),
            where_expr,
            having_modifier,
            multi_level: None,
            order_by_item_list: Box::default(),
            limit: None,
            ty: matched.ty,
            error_mode,
            signature: matched.signature,
        }));
        let order_by_item_list = match &modifiers.order_by {
            Some(order_by) => self
                .resolve_aggregate_order_by(subject, order_by, &mut call, distinct, scope, false)?,
            None => Vec::new(),
        };
        let limit = modifiers
            .limit_offset
            .as_ref()
            .map(|limit_offset| self.resolve_aggregate_limit(subject, limit_offset))
            .transpose()?;
        self.reject_aggregation_nested_in_aggregate_arguments(before, analytic_before, span)?;
        if modifiers.null_handling.is_some()
            && !options.window.is_some_and(|window| window.null_handling)
        {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {}",
                    function.sql_name()
                ),
            ));
        }
        if let r::Expr::AggregateFunctionCall(aggregate) = &mut call {
            aggregate.order_by_item_list = order_by_item_list.into_boxed_slice();
            aggregate.limit = limit;
        }
        attach_call_hints(call, hint_list)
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
        self.note_a_hoisted_match_recognize_aggregate(span);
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
        let match_recognize_depth = self.enter_match_recognize_aggregate_arguments();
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
        self.leave_match_recognize_aggregate_arguments(match_recognize_depth);
        resolved
    }

    fn reject_aggregation_nested_in_aggregate_arguments(
        &self,
        before: usize,
        analytic_before: usize,
        span: Span,
    ) -> Result<()> {
        self.reject_multi_level_aggregation(before, span)?;
        if self.num_analytic_functions() > analytic_before {
            return Err(Error::invalid_clause(
                Some(span),
                "Analytic functions cannot be arguments to aggregate functions",
            ));
        }
        Ok(())
    }
}

struct CatalogAggregateCall<'a> {
    distinct: bool,
    span: Span,
    error_mode: r::ErrorMode,
    scope: &'a Scope,
    modifiers: &'a ast::CallModifiers,
    hint_list: Vec<r::ResolvedOption>,
    before: usize,
    analytic_before: usize,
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

fn differential_privacy_function(
    function: BuiltinFunction,
    at: Span,
) -> Result<Option<BuiltinFunction>> {
    match differential_privacy_variant(function) {
        Some(DifferentialPrivacyVariant::Registered(variant)) => Ok(Some(variant)),
        Some(DifferentialPrivacyVariant::Unregistered) => Err(Error::name_not_found(
            Some(at),
            an_unregistered_variant(function),
        )),
        None => Ok(None),
    }
}

fn an_unregistered_variant(function: BuiltinFunction) -> String {
    format!(
        "Function not found: `$differential_privacy_{}`",
        function.name()
    )
}

pub fn is_an_unregistered_differential_privacy_function(sentence: &str) -> bool {
    BuiltinFunction::ALL.iter().any(|&function| {
        matches!(
            differential_privacy_variant(function),
            Some(DifferentialPrivacyVariant::Unregistered)
        ) && sentence == an_unregistered_variant(function)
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
