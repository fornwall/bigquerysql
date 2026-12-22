use super::call::ModifiedAggregate;
use super::*;
use crate::analyzer::{
    ORDER_BY_PRODUCER, OrderByOrdinals, SortKey, classify_sort_key, order_by_item,
    reject_order_by_collate,
};

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_aggregate_where_modifier(
        &mut self,
        where_clause: &ast::WhereClause,
        scope: &Scope,
    ) -> Result<Box<r::Expr>> {
        let context = ExprContext {
            clause: "WHERE modifier",
            post_group_by: self.expr_context.post_group_by,
            ..ExprContext::default()
        };
        let predicate = self.resolve_expr_in(context, &where_clause.expr, scope)?;
        self.coerce_to_bool(predicate, "WHERE modifier", where_clause.expr.span())
            .map(Box::new)
    }

    pub(super) fn reject_threshold_aggregate_modifiers(
        &self,
        modifiers: &ast::CallModifiers,
        at: Span,
    ) -> Result<()> {
        if self.privacy_mode() == Some(PrivacyMode::AggregationThreshold)
            && let Some(modifier) = grouping_or_filter_modifier(modifiers)
        {
            return Err(Error::invalid_clause_argument(
                Some(at),
                format!(
                    "Aggregation Threshold Aggregation does not support aggregate functions with \
                     {modifier} modifiers"
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn resolve_aggregate_having_modifier(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
        having: &ast::HavingModifier,
    ) -> Result<Box<r::AggregateHavingModifier>> {
        if let Function::Builtin(function) = aggregate.function
            && !function.definition().having_modifier
        {
            return Err(aggregate.modifier_in_arguments("HAVING", having.span));
        }
        let expr = self.in_aggregate_arguments(|analyzer| {
            analyzer.resolve_expr(&having.expr, aggregate.scope)
        })?;
        if !types::supports_ordering(expr.ty()) {
            return Err(Error::type_mismatch(
                Some(having.span),
                format!(
                    "HAVING modifier does not support expressions of type {}",
                    expr.ty().short_type_name()
                ),
            ));
        }
        Ok(Box::new(r::AggregateHavingModifier {
            kind: having.kind,
            expr,
        }))
    }

    // Inlined, its frame would weigh on every aggregate modifier that recurses.
    #[inline(never)]
    pub(super) fn resolve_aggregate_order_by(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
        order_by: &ast::OrderBy,
        resolved: &mut r::AggregateCall,
    ) -> Result<Vec<r::OrderByItem>> {
        let (scope, multi_level) = (aggregate.scope, aggregate.multi_level);
        if !aggregate.supports_order_by_arguments() {
            return Err(aggregate.modifier_in_arguments("ORDER BY", order_by.span));
        }
        if resolved.args.is_empty() {
            return Err(Error::invalid_clause_argument(
                Some(order_by.span),
                "ORDER BY in aggregate function call with no arguments is not allowed",
            ));
        }
        let mut resolved_order = Vec::with_capacity(order_by.items.len());
        let mut any_ordinal = false;
        for item in &order_by.items {
            let expr = self.in_aggregate_level(multi_level, |analyzer| {
                if multi_level {
                    analyzer.resolve_ordering_expr(&item.expr, scope)
                } else {
                    analyzer.resolve_expr(&item.expr, scope)
                }
            })?;
            if multi_level && self.has_grouping_call() {
                return Err(Error::invalid_clause_argument(
                    Some(order_by.span),
                    "GROUPING function not allowed in ORDER BY modifier of a multi-level aggregate.",
                ));
            }
            match classify_sort_key(expr, item.span, OrderByOrdinals::Allowed)? {
                SortKey::Ordinal(_) => any_ordinal = true,
                SortKey::Expr(expr) => resolved_order.push((item, expr)),
            }
        }
        if any_ordinal {
            return Err(Error::invalid_clause_argument(
                Some(order_by.span),
                "Aggregate functions do not allow ORDER BY by index in arguments",
            ));
        }
        if resolved.distinct {
            for (item, expr) in &resolved_order {
                // BigQuery's message says "arguments", and the delimiter of STRING_AGG does not count.
                if !same_expression_for_group_by(&resolved.args[0], expr) {
                    return Err(Error::invalid_clause_argument(
                        Some(item.span),
                        "An aggregate function that has both DISTINCT and ORDER BY arguments \
                         can only ORDER BY expressions that are arguments to the function",
                    ));
                }
            }
        }
        for (item, expr) in &resolved_order {
            reject_order_by_collate(item)?;
            if item.options.is_some() {
                return Err(Error::unsupported("`OPTIONS` in aggregate ORDER BY"));
            }
            types::reject_unorderable_order_by(expr.ty(), item.span)?;
        }

        let mut order_by_item_list = Vec::new();
        for (index, (item, expr)) in resolved_order.into_iter().enumerate() {
            let column = match expr {
                r::Expr::ColumnRef {
                    column,
                    is_correlated: false,
                } => column,
                expr => {
                    if multi_level {
                        return Err(Error::invalid_clause_argument(
                            Some(item.span),
                            "ORDER BY argument is neither an aggregate function nor a grouping key.",
                        ));
                    }
                    match self.aggregation().precomputed_column_of(&expr).cloned() {
                        Some(column) => column,
                        None => {
                            let column = self.new_column_for_expr(
                                ORDER_BY_PRODUCER,
                                format!("$orderbycol{}", index + 1),
                                &expr,
                            );
                            self.aggregation_mut()
                                .pre_aggregate_list
                                .push(r::ComputedColumn {
                                    column: column.clone(),
                                    expr,
                                });
                            column
                        }
                    }
                }
            };
            if let Some(computed) = self.aggregation().precomputed(column.id) {
                for arg in &mut resolved.args {
                    if same_expression_for_group_by(arg, &computed.expr) {
                        *arg = r::Expr::local_column_ref(column.clone());
                    }
                }
            }
            order_by_item_list.push(order_by_item(
                r::KeyColumnRef::local(column),
                item.direction,
                item.null_order.as_ref(),
            ));
        }
        Ok(order_by_item_list)
    }

    pub(super) fn resolve_aggregate_limit(
        &mut self,
        aggregate: &ModifiedAggregate<'_>,
        limit_offset: &ast::LimitOffset,
    ) -> Result<Box<r::Expr>> {
        if !aggregate.supports_order_by_arguments() {
            return Err(aggregate.modifier_in_arguments("LIMIT", limit_offset.span));
        }
        if let Some(offset) = &limit_offset.offset {
            return Err(aggregate.modifier_in_arguments("OFFSET", offset.span()));
        }
        if let Some(all) = limit_offset.limit.all {
            return Err(Error::invalid_clause_argument(
                Some(all.span),
                "LIMIT ALL in aggregate function arguments is not supported",
            ));
        }
        let expr = limit_offset
            .limit
            .expr
            .as_ref()
            .expect("LIMIT has either an expression or ALL");
        Ok(Box::new(self.resolve_limit_operand(
            expr,
            &Scope::default(),
            LimitOperandClause::Limit,
        )?))
    }
}

/// The modifier of a call that restricts or groups its rows, which privacy queries do not allow.
pub(super) fn grouping_or_filter_modifier(modifiers: &ast::CallModifiers) -> Option<&'static str> {
    if modifiers.group_by.is_some() {
        Some("GROUP BY")
    } else {
        modifiers.where_clause.as_ref().map(|_| "WHERE filter")
    }
}

impl ModifiedAggregate<'_> {
    /// Whether the function is a routine, whose calls BigQuery inlines.
    pub(super) fn is_routine(&self) -> bool {
        matches!(self.function, Function::UserDefined(function)
            if function.catalog_function_options().is_none())
    }

    pub(super) fn supports_order_by_arguments(&self) -> bool {
        match self.function {
            Function::Builtin(function) => function.supports_order_by_arguments(),
            Function::UserDefined(function) => {
                (function.catalog_function_options()).is_some_and(|it| it.order_by_and_limit)
            }
        }
    }

    pub(super) fn supports_null_handling(&self) -> bool {
        let window = match self.function {
            Function::Builtin(function) => function.window(),
            Function::UserDefined(function) => {
                function.catalog_function_options().and_then(|it| it.window)
            }
        };
        window.is_some_and(|window| window.null_handling)
    }

    pub(super) fn null_handling_not_allowed(&self) -> Error {
        let name = match self.function {
            Function::Builtin(function) => &function.null_handling_error_name(&self.call.name),
            Function::UserDefined(_) => &*self.call.name,
        };
        Error::invalid_clause(
            Some(self.call.span),
            format!("IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function {name}"),
        )
    }

    pub(super) fn modifier_in_arguments(&self, modifier: &str, at: Span) -> Error {
        let name = match self.function {
            // FIRST and LAST order by match row number, and reject an ORDER BY under their
            // bare name.
            Function::Builtin(function)
                if modifier == "ORDER BY" && function.orders_by_match_row_number() =>
            {
                function.sql_name()
            }
            function => functions::capitalized_qualified_name(function, &self.call.name),
        };
        Error::invalid_clause_argument(
            Some(at),
            format!("{name} does not support {modifier} in arguments"),
        )
    }
}
