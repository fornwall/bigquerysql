use super::*;
use crate::analyzer::{
    ORDER_BY_PRODUCER, OrderByOrdinals, SortKey, classify_sort_key, null_order_mode, order_by_item,
    reject_order_by_collate,
};
use crate::function::UserDefinedFunction;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_aggregate_where_modifier(
        &mut self,
        where_clause: &ast::WhereClause,
        scope: &Scope,
    ) -> Result<Box<r::Expr>> {
        let context = ExprContext {
            clause: "WHERE modifier",
            post_group_by: self.expr_context.post_group_by,
            with_expression_columns_forbidden_below: self.with_expression_columns.len(),
            ..ExprContext::default()
        };
        let predicate = self.in_context(context, |analyzer| {
            analyzer.resolve_expr(&where_clause.expr, scope)
        })?;
        self.coerce_to_bool(predicate, "WHERE modifier", where_clause.expr.span())
            .map(Box::new)
    }

    pub(super) fn reject_threshold_aggregate_modifiers(
        &self,
        modifiers: &ast::CallModifiers,
        at: Span,
    ) -> Result<()> {
        if self.privacy_mode() == Some(PrivacyMode::AggregationThreshold) {
            let unsupported = if modifiers.group_by.is_some() {
                Some("GROUP BY")
            } else if modifiers.where_clause.is_some() {
                Some("WHERE filter")
            } else if modifiers.having.is_some() {
                Some("HAVING filter")
            } else {
                None
            };
            if let Some(modifier) = unsupported {
                return Err(Error::invalid_clause_argument(
                    Some(at),
                    format!(
                        "Aggregation Threshold Aggregation does not support aggregate functions \
                         with {modifier} modifiers"
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn resolve_aggregate_having_modifier(
        &mut self,
        function: ModifiedAggregate<'_>,
        having: &ast::HavingModifier,
        arg_scope: &Scope,
    ) -> Result<Box<r::AggregateHavingModifier>> {
        if !function.supports_having_modifier() {
            return Err(function.modifier_in_arguments("HAVING", having.span));
        }
        let expr =
            self.in_aggregate_arguments(|analyzer| analyzer.resolve_expr(&having.expr, arg_scope))?;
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
            kind: match having.kind {
                ast::HavingModifierKind::Max => r::AggregateHavingModifierKind::Max,
                ast::HavingModifierKind::Min => r::AggregateHavingModifierKind::Min,
            },
            expr,
        }))
    }

    // Inlined, its frame would weigh on every aggregate modifier that recurses.
    #[inline(never)]
    pub(super) fn resolve_aggregate_order_by(
        &mut self,
        function: ModifiedAggregate<'_>,
        order_by: &ast::OrderBy,
        call: &mut r::Expr,
        distinct: bool,
        arg_scope: &Scope,
        multi_level: bool,
    ) -> Result<Vec<r::OrderByItem>> {
        if !function.supports_order_by_arguments() {
            return Err(function.modifier_in_arguments("ORDER BY", order_by.span));
        }
        let Some(aggregate) = call.as_aggregate_call() else {
            unreachable!("an aggregate ORDER BY is resolved against the call it modifies")
        };
        if aggregate.args.is_empty() {
            return Err(Error::invalid_clause_argument(
                Some(order_by.span),
                "ORDER BY in aggregate function call with no arguments is not allowed",
            ));
        }
        let mut resolved_order = Vec::with_capacity(order_by.items.len());
        let mut any_ordinal = false;
        for item in &order_by.items {
            let null_order = null_order_mode(item.null_order.as_ref());
            let expr = self.in_aggregate_level(multi_level, |analyzer| {
                if multi_level {
                    analyzer.resolve_ordering_expr(&item.expr, arg_scope)
                } else {
                    analyzer.resolve_expr(&item.expr, arg_scope)
                }
            })?;
            if multi_level && self.has_grouping_call() {
                return Err(Error::invalid_clause_argument(
                    Some(order_by.span),
                    "GROUPING function not allowed in ORDER BY modifier of a multi-level aggregate.",
                ));
            }
            match classify_sort_key(expr, item.expr.span(), OrderByOrdinals::Allowed)? {
                SortKey::Ordinal(_) => any_ordinal = true,
                SortKey::Expr(expr) => resolved_order.push((item, expr, null_order)),
            }
        }
        if any_ordinal {
            return Err(Error::invalid_clause_argument(
                Some(order_by.span),
                "Aggregate functions do not allow ORDER BY by index in arguments",
            ));
        }
        if distinct {
            for (item, expr, _) in &resolved_order {
                if !aggregate
                    .args
                    .iter()
                    .any(|arg| same_expression_for_group_by(arg, expr))
                {
                    return Err(Error::invalid_clause_argument(
                        Some(item.span),
                        "An aggregate function that has both DISTINCT and ORDER BY arguments \
                         can only ORDER BY expressions that are arguments to the function",
                    ));
                }
            }
        }
        for (item, expr, _) in &resolved_order {
            reject_order_by_collate(item)?;
            if item.options.is_some() {
                return Err(Error::unsupported("`OPTIONS` in aggregate ORDER BY"));
            }
            types::reject_unorderable_order_by(expr.ty(), item.expr.span())?;
        }

        let mut order_by_item_list = Vec::new();
        for (index, (item, expr, null_order)) in resolved_order.into_iter().enumerate() {
            let column = match expr {
                r::Expr::ColumnRef {
                    column,
                    is_correlated: false,
                } => column,
                expr => {
                    if multi_level {
                        return Err(Error::invalid_clause_argument(
                            Some(item.expr.span()),
                            "ORDER BY argument is neither an aggregate function nor a grouping key.",
                        ));
                    }
                    let existing = self.aggregation.as_ref().and_then(|agg| {
                        agg.pre_aggregate_list
                            .iter()
                            .find(|cc| same_expression_for_group_by(&cc.expr, &expr))
                            .map(|cc| cc.column.clone())
                    });
                    match existing {
                        Some(column) => column,
                        None => {
                            let column = self.new_column_for_expr(
                                ORDER_BY_PRODUCER,
                                format!("$orderbycol{}", index + 1),
                                &expr,
                            );
                            self.aggregation
                                .as_mut()
                                .expect("aggregate call has query aggregation state")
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
            if let r::Expr::AggregateFunctionCall(aggregate) = &mut *call
                && let Some(computed) = self.aggregation.as_ref().and_then(|agg| {
                    agg.pre_aggregate_list
                        .iter()
                        .find(|cc| cc.column.id == column.id)
                })
            {
                for arg in &mut aggregate.args {
                    if same_expression_for_group_by(arg, &computed.expr) {
                        *arg = r::Expr::local_column_ref(column.clone());
                    }
                }
            }
            order_by_item_list.push(order_by_item(
                r::KeyColumnRef::local(column),
                item.direction == ast::OrderingDirection::Desc,
                null_order,
            ));
        }
        Ok(order_by_item_list)
    }

    pub(super) fn resolve_aggregate_limit(
        &mut self,
        function: ModifiedAggregate<'_>,
        limit_offset: &ast::LimitOffset,
    ) -> Result<Box<r::Expr>> {
        if !function.supports_order_by_arguments() {
            return Err(function.modifier_in_arguments("LIMIT", limit_offset.span));
        }
        if let Some(offset) = &limit_offset.offset {
            return Err(function.modifier_in_arguments("OFFSET", offset.span()));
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
            &Scope::empty(),
            LimitOperandClause::Limit,
        )?))
    }
}

#[derive(Clone, Copy)]
pub(super) enum ModifiedAggregate<'a> {
    Builtin(BuiltinFunction),
    Catalog {
        function: &'a dyn UserDefinedFunction,
        options: crate::catalog::CatalogFunctionOptions,
    },
}

impl ModifiedAggregate<'_> {
    fn supports_having_modifier(self) -> bool {
        match self {
            ModifiedAggregate::Builtin(function) => function.supports_having_modifier(),
            ModifiedAggregate::Catalog { .. } => true,
        }
    }

    fn supports_order_by_arguments(self) -> bool {
        match self {
            ModifiedAggregate::Builtin(function) => function.supports_order_by_arguments(),
            ModifiedAggregate::Catalog { options, .. } => options.order_by_and_limit,
        }
    }

    fn modifier_in_arguments(self, modifier: &'static str, at: Span) -> Error {
        match self {
            // FIRST and LAST order by match row number, and reject an ORDER BY under their
            // bare name.
            ModifiedAggregate::Builtin(function)
                if modifier == "ORDER BY" && function.orders_by_match_row_number() =>
            {
                modifier_in_arguments(
                    &function.sql_name(),
                    modifier,
                    at,
                    AnalysisKind::InvalidClauseArgument,
                )
            }
            ModifiedAggregate::Builtin(function) => {
                builtin_modifier_in_arguments(function, modifier, at)
            }
            ModifiedAggregate::Catalog { function, .. } => modifier_in_arguments(
                &format!("Aggregate function {}", function.sql_name()),
                modifier,
                at,
                AnalysisKind::InvalidClauseArgument,
            ),
        }
    }
}

fn modifier_in_arguments(
    qualified_name: &str,
    modifier: &str,
    at: Span,
    kind: AnalysisKind,
) -> Error {
    Error::analysis_of(
        kind,
        Some(at),
        format!("{qualified_name} does not support {modifier} in arguments"),
    )
}

pub(super) fn user_defined_modifier_in_arguments(name: &str, modifier: &str, at: Span) -> Error {
    modifier_in_arguments(
        &format!("Aggregate function {name}"),
        modifier,
        at,
        AnalysisKind::InvalidClause,
    )
}

pub(super) fn builtin_modifier_in_arguments(
    function: BuiltinFunction,
    modifier: &'static str,
    at: Span,
) -> Error {
    modifier_in_arguments(
        &functions::capitalized_qualified_sql_name(function),
        modifier,
        at,
        AnalysisKind::InvalidClauseArgument,
    )
}
