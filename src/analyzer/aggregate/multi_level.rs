use super::*;

impl Analyzer<'_> {
    pub(super) fn validate_aggregate_group_by(
        &self,
        group_by: &ast::GroupBy,
        modifiers: Option<&ast::CallModifiers>,
        function: BuiltinFunction,
        span: Span,
    ) -> Result<()> {
        let refuse = |at, message: &str| Error::invalid_clause_argument(Some(at), message);
        if modifiers.is_some_and(|modifiers| modifiers.having_modifier.is_some()) {
            return Err(refuse(
                group_by.span,
                "GROUP BY cannot be used with a HAVING MAX/MIN modifier.",
            ));
        }
        let ast::GroupByKind::Items(items) = &group_by.kind else {
            return Err(refuse(
                group_by.span,
                "GROUP BY ALL is not supported inside an aggregate function.",
            ));
        };
        if items.is_empty() {
            return Err(refuse(
                group_by.span,
                "GROUP BY modifiers list cannot be empty.",
            ));
        }
        for item in items {
            let rejected = match &item.kind {
                ast::GroupingItemKind::Empty => Some((
                    item.span,
                    "GROUP BY () is not supported inside an aggregate function.",
                )),
                ast::GroupingItemKind::RollupOrCube(node) => Some((
                    node.span,
                    match node.kind {
                        ast::RollupOrCubeKind::Rollup => {
                            "GROUP BY ROLLUP is not supported inside an aggregate function."
                        }
                        ast::RollupOrCubeKind::Cube => {
                            "GROUP BY CUBE is not supported inside an aggregate function."
                        }
                    },
                )),
                ast::GroupingItemKind::GroupingSets(node) => Some((
                    node.span,
                    "GROUP BY GROUPING SETS is not supported inside an aggregate function.",
                )),
                ast::GroupingItemKind::Expr(_) => None,
            };
            if let Some((at, message)) = rejected {
                return Err(refuse(at, message));
            }
            if let Some(order) = &item.order {
                return Err(refuse(
                    order.span,
                    "GROUP BY does not support order specification outside pipe AGGREGATE",
                ));
            }
            if let Some(alias) = &item.alias {
                return Err(refuse(
                    alias.span,
                    "GROUP BY expressions in an aggregate function cannot have aliases.",
                ));
            }
        }
        if group_by.and_order_by {
            return Err(refuse(
                group_by.span,
                "GROUP AND ORDER BY is not supported outside pipe AGGREGATE.",
            ));
        }
        if !self.expr_context.allows_aggregation {
            return Err(refuse(
                span,
                &format!(
                    "Aggregate function {} not allowed in {}",
                    function.sql_name(),
                    self.expr_context.refusing_clause()
                ),
            ));
        }
        let differential_privacy_variant = self.privacy_mode()
            == Some(PrivacyMode::DifferentialPrivacy)
            && (function == BuiltinFunction::Grouping
                || super::call::differential_privacy_variant(function).is_some());
        if differential_privacy_variant || !function.supports_group_by_modifier() {
            let label = if differential_privacy_variant {
                " Anonymization / Differential Privacy Function"
            } else {
                " Function"
            };
            return Err(refuse(
                span,
                &format!(
                    "{}{label} does not support GROUP BY modifiers",
                    function.sql_name()
                ),
            ));
        }
        Ok(())
    }

    /// Replaces the enclosing aggregation with a multi-level aggregate's own,
    /// which starts with the grouping keys it inherits.
    // Inlined, its temporaries would weigh on the frame that resolves the arguments.
    #[inline(never)]
    pub(super) fn enter_multi_level_aggregation(&mut self, scope: &Scope) -> EnclosingAggregation {
        let match_recognize_depth = self.match_recognize.enter_aggregate_arguments();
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
        let enclosing = EnclosingAggregation {
            aggregation: self.aggregation.replace(local),
            match_recognize_depth,
        };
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
        enclosing
    }

    /// Restores the enclosing aggregation, moving the multi-level aggregate's
    /// grouping into its resolved call.
    // Inlined, its temporaries would weigh on the frame that resolves the arguments.
    #[inline(never)]
    pub(super) fn leave_multi_level_aggregation(
        &mut self,
        enclosing: EnclosingAggregation,
        call: Result<r::Expr>,
    ) -> Result<r::Expr> {
        let local = self
            .restore_enclosing_aggregation(enclosing)
            .expect("multi-level aggregate state");
        let mut call = call?;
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
        Ok(call)
    }

    /// Puts back what entering a multi-level aggregation replaced and returns
    /// the aggregation in its place.
    pub(super) fn restore_enclosing_aggregation(
        &mut self,
        enclosing: EnclosingAggregation,
    ) -> Option<Aggregation> {
        self.match_recognize
            .leave_aggregate_arguments(enclosing.match_recognize_depth);
        std::mem::replace(&mut self.aggregation, enclosing.aggregation)
    }

    /// Resolves a multi-level aggregate's GROUP BY modifier into the keys of
    /// its own aggregation.
    pub(super) fn resolve_aggregate_group_by(&mut self, group_by: &ast::GroupBy) -> Result<()> {
        let ast::GroupByKind::Items(items) = &group_by.kind else {
            unreachable!("validated aggregate GROUP BY");
        };
        let scope = Rc::clone(
            &self
                .aggregation
                .as_ref()
                .expect("multi-level aggregate state")
                .pre_scope,
        );
        for item in items {
            let ast::GroupingItemKind::Expr(expr) = &item.kind else {
                unreachable!("validated aggregate grouping item");
            };
            let key = self.in_context(
                ExprContext::clause("GROUP BY inside aggregate"),
                |analyzer| analyzer.resolve_expr(expr, &scope),
            )?;
            if let Some(description) = types::ungroupable_description(key.ty()) {
                return Err(Error::type_mismatch(
                    Some(item.span),
                    format!("GROUP BY modifier has type {description}, which is not groupable."),
                ));
            }
            if let r::Expr::Literal {
                value,
                has_explicit_type: false,
                ..
            } = &key
            {
                return Err(Error::invalid_clause_argument(
                    Some(item.span),
                    if matches!(value, r::Value::Int64(_)) {
                        "GROUP BY modifiers cannot specify ordinals."
                    } else {
                        "GROUP BY modifiers cannot be literal values."
                    },
                ));
            }
            self.reject_struct_group_by_key(&key)?;
            self.add_aggregate_group_key(key);
        }
        let hints = self.resolve_hint(group_by.hint.as_ref())?;
        self.aggregation
            .as_mut()
            .expect("multi-level aggregate state")
            .hints = hints;
        Ok(())
    }

    pub(super) fn add_aggregate_group_key(&mut self, key: r::Expr) {
        if self
            .aggregation
            .as_ref()
            .is_some_and(|agg| agg.field_path_key(&key).is_some())
        {
            return;
        }
        let column = self.new_column_for_expr("$group_by_list", "$groupbymod", &key);
        let agg = self
            .aggregation
            .as_mut()
            .expect("multi-level aggregate state");
        agg.has_group_by = true;
        agg.record_grouped_path(&key, column.clone());
        agg.push_group_key(column, key, None);
    }

    pub(super) fn reject_nested_grouping(&self, span: Span) -> Result<()> {
        if self.has_grouping_call() {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Multi-level aggregate function does not support GROUPING as a nested aggregate function.",
            ));
        }
        Ok(())
    }

    /// Resolves the HAVING clause after a multi-level aggregate's GROUP BY
    /// modifier.
    pub(super) fn resolve_multi_level_having(
        &mut self,
        having: &ast::Having,
        scope: &Scope,
    ) -> Result<Box<r::Expr>> {
        let predicate =
            self.in_aggregate_level(true, |analyzer| analyzer.resolve_expr(&having.expr, scope))?;
        if self.has_grouping_call() {
            return Err(Error::invalid_clause_argument(
                Some(having.expr.span()),
                "GROUPING function not allowed in HAVING modifier of a multi-level aggregate.",
            ));
        }
        self.coerce_to_bool(predicate, "HAVING modifier", having.expr.span())
            .map(Box::new)
    }

    pub(super) fn in_aggregate_level<T>(
        &mut self,
        multi_level: bool,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if !multi_level {
            return self.in_aggregate_arguments(f);
        }
        let match_recognize_post_grouping = self.match_recognize.enter_post_grouping();
        let resolved = self.in_context(
            ExprContext {
                clause: "multi-level aggregate",
                allows_aggregation: true,
                analytic: AnalyticContext::Forbidden,
                post_group_by: true,
                with_expression_columns_forbidden_below: self.with_expression_columns.len(),
                ..ExprContext::default()
            },
            f,
        );
        self.match_recognize
            .leave_post_grouping(match_recognize_post_grouping);
        resolved
    }

    pub(in crate::analyzer) fn multi_level_argument_grouping(&self) -> Option<&Aggregation> {
        self.aggregation
            .as_ref()
            .filter(|agg| self.expr_context.post_group_by && agg.is_multi_level)
            .or_else(|| {
                self.enclosing_queries.iter().rev().find_map(|level| {
                    level
                        .aggregation
                        .as_ref()
                        .filter(|agg| level.post_group_by && agg.is_multi_level)
                })
            })
    }

    pub(in crate::analyzer) fn post_grouping_argument(
        &self,
        mut expr: r::Expr,
        path: &ast::PathExpression,
    ) -> Result<r::Expr> {
        let Some(agg) = self.multi_level_argument_grouping() else {
            return Ok(expr);
        };
        let mut root = &expr;
        loop {
            match field_path_step(root) {
                FieldPathStep::ArgumentRoot(_, _, r::ArgumentKind::Aggregate) => break,
                FieldPathStep::StructField(base, ..)
                | FieldPathStep::ProtoField(base, ..)
                | FieldPathStep::JsonField(base, ..)
                | FieldPathStep::GraphProperty(base, ..) => root = base,
                FieldPathStep::Root(_)
                | FieldPathStep::ArgumentRoot(..)
                | FieldPathStep::NotAFieldPath => return Ok(expr),
            }
        }
        let mut cursor = &mut expr;
        loop {
            if let Some(column) = agg.field_path_key(cursor).or_else(|| {
                self.enclosing_queries.iter().rev().find_map(|level| {
                    level
                        .aggregation
                        .as_ref()
                        .filter(|agg| level.post_group_by && agg.is_multi_level)
                        .and_then(|agg| agg.field_path_key(cursor))
                })
            }) {
                *cursor = self.column_ref(column);
                break;
            }
            match cursor {
                r::Expr::ArgumentRef {
                    argument_kind: r::ArgumentKind::Aggregate,
                    ..
                } => {
                    return Err(Error::not_grouped_or_aggregated(
                        Some(path.span),
                        format!(
                            "{} expression references column {} which is neither grouped nor aggregated",
                            self.expr_context.refusing_clause(),
                            path.to_sql()
                        ),
                    ));
                }
                r::Expr::GetStructField { expr, .. }
                | r::Expr::GetProtoField { expr, .. }
                | r::Expr::GetJsonField { expr, .. } => cursor = expr,
                _ => break,
            }
        }
        Ok(expr)
    }

    pub(super) fn reject_multi_level_aggregation(&self, before: usize, span: Span) -> Result<()> {
        let grew = self
            .aggregation
            .as_ref()
            .is_some_and(|agg| agg.aggregate_list.len() > before);
        if grew {
            return Err(Error::invalid_clause(
                Some(span),
                "Multi-level aggregation requires the enclosing aggregate function to have one \
                 or more GROUP BY modifiers.",
            ));
        }
        Ok(())
    }
}

/// What a multi-level aggregate's own aggregation replaces while its
/// arguments and modifiers resolve.
pub(super) struct EnclosingAggregation {
    aggregation: Option<Aggregation>,
    match_recognize_depth: Option<usize>,
}
