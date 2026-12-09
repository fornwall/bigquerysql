use super::*;
use crate::analyzer::NamedColumn;
use crate::analyzer::scope::RangeVariable;
use crate::analyzer::select::SelectOutput;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn select_item_findings(&self, item: &SelectItem<'_>) -> (bool, bool) {
        match item {
            SelectItem::Expr {
                contains_group_by_modifiers: true,
                has_outer_analytic,
                ..
            } => (true, *has_outer_analytic),
            SelectItem::Star {
                dot_star_source: Some(source),
                ..
            } => (source.has_aggregation, source.has_analytic),
            _ => self.expr_findings(item.resolved()),
        }
    }

    pub(in crate::analyzer) fn expr_findings(&self, expr: &r::Expr) -> (bool, bool) {
        let has_aggregation = self
            .aggregation
            .as_ref()
            .is_some_and(|agg| agg.reads_aggregate(expr))
            || reads_column(expr, &|id| self.analytic.computes_from_aggregate(id));
        (has_aggregation, self.reads_analytic(expr))
    }

    pub(in crate::analyzer) fn validate_column_for_aggregate_or_analytic_support(
        &self,
        column: &r::ResolvedColumn,
        written: &str,
        at: Span,
    ) -> Result<()> {
        let Some(finding) = self
            .select_findings
            .iter()
            .find(|finding| finding.column == column.id)
        else {
            return Ok(());
        };
        if finding.has_analytic
            && let AnalyticContext::InAnalyticArgument(at) = self.expr_context.analytic
        {
            return Err(Error::invalid_clause(
                Some(at),
                "Analytic function cannot be an argument of another analytic function",
            ));
        }
        validate_aggregate_and_analytic_support(
            AggregateAndAnalyticFindings {
                contains_group_by_modifiers: false,
                has_aggregation: finding.has_aggregation,
                has_analytic: finding.has_analytic,
            },
            written,
            &self.expr_context,
            at,
        )
    }

    pub(in crate::analyzer) fn reads_analytic(&self, expr: &r::Expr) -> bool {
        reads_column(expr, &|id| {
            self.analytic.computes(id)
                || self
                    .select_projects
                    .after_analytic
                    .iter()
                    .any(|cc| cc.column.id == id)
        })
    }

    pub(in crate::analyzer) fn second_pass_item(
        &mut self,
        index: usize,
        item: &SelectItem<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some(agg) = &self.aggregation
            && let Some(column) = agg.select_column_key(index)
        {
            return Ok(r::Expr::local_column_ref(column.clone()));
        }
        let SelectItem::Expr {
            ast,
            name: _,
            resolved,
            contains_group_by_modifiers: _,
            has_outer_analytic: _,
            is_dot_star_replacement: _,
        } = item
        else {
            let reject = |named: &str| {
                Err(Error::not_grouped_or_aggregated(
                    Some(item.span()),
                    format!(
                        "Star expansion expression references column {named} which is neither \
                         grouped nor aggregated"
                    ),
                ))
            };
            let r::Expr::ColumnRef { column, .. } = item.resolved() else {
                return reject(item.name());
            };
            let agg = self
                .aggregation
                .as_ref()
                .expect("the second pass only runs with an aggregation context");
            return match agg.grouped_as(column.id) {
                Some(post) => Ok(r::Expr::local_column_ref(post.clone())),
                None => reject(&column.name),
            };
        };
        let Some(key) = self
            .aggregation
            .as_ref()
            .and_then(|agg| agg.expression_key(resolved))
            .cloned()
        else {
            return self.resolve_expr(ast, scope);
        };
        // The item matches a GROUP BY expression, whose column stands in for it when it does not
        // resolve on its own, so no error from resolving it is reported.
        let unreported = std::mem::replace(&mut self.ungrouped_reference_unreported, true);
        let item = self.resolve_expr(ast, scope);
        self.ungrouped_reference_unreported = unreported;
        Ok(item.unwrap_or_else(|_| r::Expr::local_column_ref(key)))
    }

    pub(in crate::analyzer) fn resolve_ordering_expr(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let post_group_by_error = match self.resolve_expr(expr, scope) {
            Ok(resolved) => return Ok(resolved),
            Err(err) => err,
        };
        if self.expr_context.is_post_distinct {
            return Err(post_group_by_error);
        }
        let Some(pre_scope) = self.aggregation.as_ref().map(|a| Rc::clone(&a.pre_scope)) else {
            return Err(post_group_by_error);
        };
        let context = ExprContext::clause("ORDER BY");
        let Ok(pre) = self.in_context(context, |a| a.resolve_expr(expr, &pre_scope)) else {
            return Err(post_group_by_error);
        };
        self.aggregation
            .as_ref()
            .and_then(|agg| agg.written_expression_key(&pre))
            .cloned()
            .map(r::Expr::local_column_ref)
            .ok_or(post_group_by_error)
    }

    pub(in crate::analyzer) fn resolve_order_by_after_distinct(
        &mut self,
        order_by: &ast::OrderBy,
        scope: &Scope,
        columns: &crate::analyzer::SharedNames,
        sources: Vec<r::Expr>,
        ordinals: crate::analyzer::OrderByOrdinals,
    ) -> Result<crate::analyzer::order_by::OrderByPlan> {
        assert_eq!(sources.len(), columns.len());
        let mut distinct = Aggregation::new(
            Rc::new(scope.with_select_aliases(columns)),
            None,
            Vec::new(),
        );
        for (source, named) in sources.into_iter().zip(columns.iter()) {
            distinct.record_grouped_path_once(&source, named.column.clone());
            distinct.push_group_key(named.column.clone(), source, None);
        }
        let saved = self.aggregation.replace(distinct);
        let context = ExprContext {
            clause: "ORDER BY clause after SELECT DISTINCT",
            post_group_by: true,
            is_post_distinct: true,
            ..ExprContext::default()
        };
        let result = self.in_context(context, |analyzer| {
            analyzer.resolve_order_by(order_by, scope, columns, ordinals)
        });
        self.aggregation = saved;
        result
    }

    pub(in crate::analyzer) fn precompute_before_aggregation(
        &mut self,
        items: &mut [SelectItem<'_>],
    ) {
        for (index, item) in items.iter_mut().enumerate() {
            if self.aggregation.is_none() {
                return;
            }
            let (has_aggregate, has_analytic) = self.select_item_findings(item);
            if has_aggregate || has_analytic || is_internal_alias(item.name()) {
                continue;
            }
            let existing = match item.resolved() {
                r::Expr::ColumnRef { column, .. } => Some(column.clone()),
                _ => None,
            };
            let column = match existing {
                Some(column) => column,
                None => {
                    let name = item.shared_name();
                    let column =
                        self.new_column_for_expr(PRE_GROUP_BY_PRODUCER, name, item.resolved());
                    let expr = item.replace_resolved(r::Expr::local_column_ref(column.clone()));
                    self.recorded_column_access.insert(column.id);
                    let agg = self
                        .aggregation
                        .as_mut()
                        .expect("checked at the top of the loop");
                    if let Some((base, names)) = field_path(&expr) {
                        agg.select_list_paths.push((base, names, column.clone()));
                    }
                    agg.pre_aggregate_list.push(r::ComputedColumn {
                        column: column.clone(),
                        expr,
                    });
                    column
                }
            };
            let agg = self
                .aggregation
                .as_mut()
                .expect("checked at the top of the loop");
            agg.pre_group_by_columns.push((index, column));
        }
    }

    /// Builds the scope aggregate arguments resolve in. `outputs` are the items' second-pass
    /// results: the first pass's analytic columns are gone by then, so only they tell which
    /// items compute a window function, over an aggregate or not.
    pub(in crate::analyzer) fn aggregate_argument_scope(
        &mut self,
        items: &[SelectItem<'_>],
        outputs: &[SelectOutput],
    ) {
        let Some(agg) = self.aggregation.as_ref() else {
            return;
        };
        let mut aliases: Vec<NamedColumn> = Vec::with_capacity(items.len());
        let mut alias_errors = Vec::new();
        let select_aliases = SelectAliases::new(items);
        for (index, (item, output)) in items.iter().zip(outputs).enumerate() {
            let name = item.name();
            let duplicated = select_aliases.is_ambiguous(name);
            let column =
                agg.pre_group_by_column(index)
                    .cloned()
                    .or_else(|| match item.resolved() {
                        r::Expr::ColumnRef { column, .. } => Some(column.clone()),
                        _ => None,
                    });
            if let Some(column) = column {
                aliases.push(NamedColumn::explicit(item.shared_name(), column));
            }
            let rejection = if duplicated {
                None
            } else if output.finding.has_aggregation || self.select_item_findings(item).0 {
                Some("Aggregations of aggregations are not allowed")
            } else if output.finding.has_analytic {
                Some("Analytic functions cannot be arguments to aggregate functions")
            } else {
                None
            };
            if let Some(rejection) = rejection {
                alias_errors.push((name.to_string(), rejection.into()));
            }
        }
        let scope = agg.pre_scope.with_aggregate_aliases(aliases, alias_errors);
        if let Some(agg) = self.aggregation.as_mut() {
            agg.pre_scope = Rc::new(scope);
        }
    }

    pub(in crate::analyzer) fn resolve_having(
        &mut self,
        having: &ast::Having,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let already_aggregating = self.aggregates();
        let context = ExprContext {
            clause: "HAVING clause",
            allows_aggregation: true,
            analytic: AnalyticContext::Forbidden,
            post_group_by: already_aggregating,
            ..ExprContext::default()
        };
        let resolved = self.in_context(context, |a| a.resolve_expr(&having.expr, scope));

        let predicate = self.coerce_to_bool(resolved?, "HAVING clause", having.expr.span())?;
        if !already_aggregating && self.aggregates() {
            return Err(Error::invalid_clause(
                Some(having.expr.span()),
                "The HAVING clause only allows aggregation if GROUP BY or SELECT list aggregation \
                 is present",
            ));
        }
        if !self.aggregates() {
            return Err(Error::invalid_clause(
                Some(having.expr.span()),
                "The HAVING clause requires GROUP BY or aggregation to be present",
            ));
        }
        Ok(predicate)
    }

    pub(in crate::analyzer) fn grouping_rewrite_of(
        &self,
        column: &r::ResolvedColumn,
    ) -> Option<&Aggregation> {
        if self.is_correlated_column(column) {
            return self.enclosing_grouping_rewrite_of(column);
        }
        if !self.expr_context.post_group_by {
            return None;
        }
        self.aggregation.as_ref()
    }

    pub(in crate::analyzer) fn range_variable_lost_to_enclosing_grouping(
        &self,
        range_var: &RangeVariable,
    ) -> bool {
        !range_var.value_table
            && range_var
                .columns
                .iter()
                .chain(range_var.pseudo_columns.iter())
                .any(|nc| self.enclosing_grouping_rewrite_of(&nc.column).is_some())
    }

    pub(in crate::analyzer) fn range_variable_lost_to_any_grouping(
        &self,
        range_var: &RangeVariable,
    ) -> bool {
        !range_var.value_table
            && range_var
                .columns
                .iter()
                .chain(range_var.pseudo_columns.iter())
                .any(|nc| self.grouping_rewrite_of(&nc.column).is_some())
    }

    pub(in crate::analyzer) fn post_grouping(
        &self,
        column: &r::ResolvedColumn,
        rest: &[ast::Identifier],
        written: impl FnOnce() -> String,
        span: Span,
    ) -> Result<(r::ResolvedColumn, usize)> {
        if self
            .with_expression_columns
            .iter()
            .any(|introduced| introduced.id == column.id)
        {
            return Ok((column.clone(), 0));
        }
        let Some(agg) = self.grouping_rewrite_of(column) else {
            return Ok((column.clone(), 0));
        };
        if agg.produces(column.id) {
            return Ok((column.clone(), 0));
        }
        if let Some(post) = agg.grouped_as(column.id) {
            return Ok((post.clone(), 0));
        }
        match agg.grouped_path_prefix(column.id, rest) {
            Some((post, consumed)) => Ok((post.clone(), consumed)),
            // second_pass_item discards this error for the GROUP BY column its item matches.
            None if self.ungrouped_reference_unreported => {
                Err(Error::not_grouped_or_aggregated(Some(span), String::new()))
            }
            None => Err(Error::not_grouped_or_aggregated(Some(span), {
                let clause = self.expr_context.ungrouped_reference_clause();
                let written = written();
                format!(
                    "{clause} expression references {written} which is {}",
                    self.expr_context.ungrouped_reference_problem()
                )
            })),
        }
    }
}
