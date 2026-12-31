use super::*;

impl Analyzer<'_> {
    pub(super) fn validate_aggregate_group_by(
        &self,
        group_by: &ast::GroupBy,
        call: &UnresolvedCall<'_>,
        function: &Function,
    ) -> Result<()> {
        let (name, span) = (&call.name, call.span);
        let builtin = match *function {
            Function::Builtin(builtin) => Some(counted_aggregate(builtin, call.args)),
            Function::UserDefined(_) => None,
        };
        if (call.modifiers).is_some_and(|modifiers| modifiers.having_modifier.is_some()) {
            reject!(
                group_by.span,
                "GROUP BY cannot be used with a HAVING MAX/MIN modifier."
            );
        }
        let ast::GroupByKind::Items(items) = &group_by.kind else {
            unreachable!("only the GROUP BY of a SELECT may be GROUP BY ALL");
        };
        for item in items {
            let (at, kind) = match &item.kind {
                ast::GroupingItemKind::Empty => (item.span, "()"),
                ast::GroupingItemKind::RollupOrCube(node) => (node.span, node.kind.keyword()),
                ast::GroupingItemKind::GroupingSets(node) => (node.span, "GROUPING SETS"),
                ast::GroupingItemKind::Expr(_) => continue,
            };
            reject!(
                at,
                "GROUP BY {kind} is not supported inside an aggregate function."
            );
        }
        if !self.expr_context.allows_aggregation {
            let name = builtin.map_or_else(|| name.to_string(), |it| it.sql_name_as(name));
            let clause = self.expr_context.error_clause();
            reject!(span, "Aggregate function {name} not allowed in {clause}");
        }
        let Some(function) = builtin.filter(|builtin| *builtin != BuiltinFunction::AiAgg) else {
            reject!(
                span,
                "GROUP BY modifiers are not yet supported on user-defined functions."
            );
        };
        let has_private_form =
            function == BuiltinFunction::Grouping || differential_privacy_form(function).is_some();
        let kind = match self.privacy_mode() {
            Some(PrivacyMode::DifferentialPrivacy) if has_private_form => {
                "Anonymization / Differential Privacy Function"
            }
            _ if function.definition().clause_modifiers => return Ok(()),
            _ => "Function",
        };
        let name = function.sql_name_as(name);
        reject!(span, "{name} {kind} does not support GROUP BY modifiers")
    }

    /// Replaces the enclosing aggregation with a multi-level aggregate's own,
    /// which starts with the grouping keys it inherits.
    // Inlined, its temporaries would weigh on the frame that resolves the arguments.
    #[inline(never)]
    pub(super) fn enter_multi_level_aggregation(
        &mut self,
        scope: &Scope,
    ) -> Option<Box<Aggregation>> {
        let outer = self.open_aggregation();
        let inherited: Vec<r::Expr> = outer
            .filter(|agg| agg.grouping_set_list.is_empty())
            .map_or_default(|agg| {
                let keys = agg.group_by_list.iter().map(|key| &key.expr);
                keys.filter(|key| is_local_path(key)).cloned().collect()
            });
        let local = Aggregation {
            is_multi_level: true,
            row_range: outer.and_then(|agg| agg.row_range.clone()),
            privacy_mode: self.privacy_mode(),
            pre_scope: self.aggregate_arguments_scope(scope),
            ..Aggregation::default()
        };
        let enclosing = self.block.aggregation.replace(Box::new(local));
        for expr in inherited {
            self.add_aggregate_group_key(expr);
        }
        enclosing
    }

    /// Restores the enclosing aggregation, moving the multi-level aggregate's
    /// grouping into its resolved call.
    // Inlined, its temporaries would weigh on the frame that resolves the arguments.
    #[inline(never)]
    pub(super) fn leave_multi_level_aggregation(
        &mut self,
        enclosing: Option<Box<Aggregation>>,
        call: Result<r::Expr>,
    ) -> Result<r::Expr> {
        let local = std::mem::replace(&mut self.block.aggregation, enclosing);
        let local = local.expect("multi-level aggregate state");
        let mut call = call?;
        let r::Expr::AggregateFunctionCall(aggregate) = &mut call else {
            unreachable!("multi-level GROUPING is rejected before resolving arguments");
        };
        let grouping = aggregate.multi_level.as_mut();
        let grouping = grouping.expect("multi-level aggregate grouping");
        grouping.group_by_list = local.group_by_list;
        grouping.hint_list = local.hints;
        grouping.aggregate_list = local.aggregate_list;
        if let Some(parent) = &mut self.block.aggregation {
            parent.pre_aggregate_list.extend(local.pre_aggregate_list);
            parent.row_range = local.row_range;
        }
        Ok(call)
    }

    pub(super) fn resolve_aggregate_group_by(&mut self, group_by: &ast::GroupBy) -> Result<()> {
        let ast::GroupByKind::Items(items) = &group_by.kind else {
            unreachable!("validated aggregate GROUP BY");
        };
        let scope = self.aggregation().pre_scope.clone();
        for item in items {
            let ast::GroupingItemKind::Expr(expr) = &item.kind else {
                unreachable!("validated aggregate grouping item");
            };
            let context = ExprContext {
                is_graph_measure: self.expr_context.is_graph_measure,
                ..ExprContext::from("GROUP BY inside aggregate")
            };
            let key = self.resolve_expr_in(context, expr, &scope)?;
            if let Some(description) = types::ungroupable_description(key.ty()) {
                return Err(mismatch!(
                    item.span,
                    "GROUP BY modifier has type {description}, which is not groupable."
                ));
            }
            if let Some(value) = types::literal_value(&key) {
                let refused = match value {
                    r::Value::Int64(_) => "specify ordinals",
                    _ => "be literal values",
                };
                reject!(item.span, "GROUP BY modifiers cannot {refused}.");
            }
            self.add_aggregate_group_key(key);
        }
        let hints = self.resolve_hint(group_by.hint.as_ref())?;
        self.aggregation_mut().hints = hints;
        Ok(())
    }

    pub(super) fn add_aggregate_group_key(&mut self, key: r::Expr) {
        if self.aggregation().field_path_key(&key).is_none() {
            self.aggregation_mut().has_group_by = true;
            self.add_group_key("$group_by_list", "$groupbymod".into(), key);
        }
    }

    pub(super) fn reject_nested_grouping(&self, span: Span) -> Result<()> {
        if self.has_grouping_call() {
            reject!(
                span,
                "Multi-level aggregate function does not support GROUPING as a nested aggregate \
                 function."
            );
        }
        Ok(())
    }

    pub(super) fn resolve_multi_level_having(
        &mut self,
        having: &ast::Having,
        scope: &Scope,
    ) -> Result<Box<r::Expr>> {
        let predicate =
            self.in_aggregate_level(true, |analyzer| analyzer.resolve_expr(&having.expr, scope))?;
        if self.has_grouping_call() {
            reject!(
                having.expr.span(),
                "GROUPING function not allowed in HAVING modifier of a multi-level aggregate."
            );
        }
        let predicate = self.coerce_to_bool(predicate, "HAVING modifier", having.expr.span());
        predicate.map(Box::new)
    }

    pub(super) fn in_aggregate_level<T>(
        &mut self,
        multi_level: bool,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if !multi_level {
            return self.in_aggregate_arguments(f);
        }
        let context = ExprContext {
            clause: "multi-level aggregate",
            allows_aggregation: true,
            is_graph_measure: self.expr_context.is_graph_measure,
            stage: Stage::AfterGrouping,
            ..ExprContext::default()
        };
        self.in_context(context, f)
    }

    /// The multi-level aggregation past whose GROUP BY the expression being resolved is.
    pub(crate) fn own_multi_level_grouping(&self) -> Option<&Aggregation> {
        let local = self.open_aggregation();
        local.filter(|agg| self.expr_context.stage.follows_grouping() && agg.is_multi_level)
    }

    pub(crate) fn multi_level_argument_grouping(&self) -> Option<&Aggregation> {
        self.multi_level_groupings().next()
    }

    fn multi_level_groupings(&self) -> impl Iterator<Item = &Aggregation> {
        let enclosing = self.enclosing_queries.iter().rev();
        let enclosing = enclosing.filter_map(EnclosingQuery::grouping);
        let own = self.own_multi_level_grouping().into_iter();
        own.chain(enclosing.filter(|agg| agg.is_multi_level))
    }

    pub(crate) fn post_grouping_argument(
        &self,
        mut expr: r::Expr,
        path: &ast::PathExpression,
    ) -> Result<r::Expr> {
        let argument_kind = match field_path_root(&expr) {
            Some(r::Expr::ArgumentRef { argument_kind, .. }) => Some(*argument_kind),
            _ => None,
        };
        if self.multi_level_argument_grouping().is_none()
            || argument_kind != Some(r::ArgumentKind::Aggregate)
        {
            return Ok(expr);
        }
        let mut prefix = &mut expr;
        loop {
            let mut groupings = self.multi_level_groupings();
            if let Some(column) = groupings.find_map(|agg| agg.field_path_key(prefix)) {
                *prefix = self.column_ref(column);
                return Ok(expr);
            }
            prefix = match prefix {
                r::Expr::GetStructField { expr, .. } | r::Expr::GetJsonField { expr, .. } => expr,
                _ => {
                    let (clause, path_sql) = (self.expr_context.clause, path.to_sql());
                    reject!(
                        path.span,
                        "{clause} expression references column {path_sql} which is neither \
                         grouped nor aggregated"
                    );
                }
            };
        }
    }
}
