use super::*;
use crate::analyzer::expr::call::UnresolvedCall;

pub(crate) struct HorizontalAggregateInput {
    array: r::Expr,
    element_column: r::ResolvedColumn,
}

impl Analyzer<'_> {
    pub(super) fn resolve_horizontal_aggregate(
        &mut self,
        function: Function,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let span = call.span;
        let unsupported = call.modifiers.and_then(|modifiers| {
            match (&modifiers.group_by, &modifiers.where_clause) {
                (Some(group_by), _) => Some((group_by.span, "multi-level aggregation")),
                (None, Some(filter)) => Some((filter.span, "WHERE clause aggregate filtering")),
                (None, None) => None,
            }
        });
        if let Some((at, modifier)) = unsupported {
            reject!(at, "Horizontal aggregates do not support {modifier}");
        }
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate {
            reject!(
                span,
                "Horizontal aggregations of horizontal aggregations are not allowed"
            );
        }
        assert!(self.block.horizontal_input.is_none());
        let context = ExprContext {
            horizontal_aggregation: HorizontalAggregationContext::InAggregate,
            ..self.expr_context.clone()
        };
        let (result, own) = self.in_own_aggregation(context, scope, |analyzer| {
            analyzer.resolve_aggregate_call_unhoisted(function, call, scope)
        });
        let input = self.block.horizontal_input.take();
        let call = result?;
        let Some(input) = input else {
            reject!(
                span,
                "Horizontal aggregation without an array-typed variable is not allowed. Normal \
                 vertical aggregation is not allowed in this syntactic context"
            );
        };
        let r::Expr::AggregateFunctionCall(aggregate) = call else {
            unreachable!("horizontal aggregate resolves an aggregate function call")
        };
        Ok(r::Expr::ArrayAggregate(Box::new(r::ArrayAggregate {
            array: input.array,
            element_column: input.element_column,
            pre_aggregate_computed_column_list: own.pre_aggregate_list,
            aggregate: r::Expr::AggregateFunctionCall(aggregate),
        })))
    }

    pub(crate) fn horizontal_aggregate_column(
        &mut self,
        expr: r::Expr,
        at: Span,
    ) -> Result<r::Expr> {
        if self.expr_context.horizontal_aggregation != HorizontalAggregationContext::InAggregate {
            return Ok(expr);
        }
        let r::Expr::ColumnRef { column, .. } = &expr else {
            return Ok(expr);
        };
        let Type::Array(element_type) = &column.ty else {
            return Ok(expr);
        };
        if let Some(input) = &self.block.horizontal_input {
            let r::Expr::ColumnRef { column: array, .. } = &input.array else {
                unreachable!("horizontal aggregation binds an array column")
            };
            if array.id != column.id {
                reject!(
                    at,
                    "Horizontal aggregation on more than one array-typed variable is not allowed. \
                     First variable: {}",
                    array.name
                );
            }
            return Ok(r::Expr::local_column_ref(input.element_column.clone()));
        }
        if expr.value_collation().is_specified() {
            return Err(Error::unsupported(
                "horizontal aggregation over collated arrays",
            ));
        }
        let element_column = self.new_column_with_collation(
            "$horizontal_aggregate",
            Arc::clone(&column.name),
            (**element_type).clone(),
            expr.value_collation().child(0).clone(),
        );
        self.block.horizontal_input = Some(HorizontalAggregateInput {
            array: expr,
            element_column: element_column.clone(),
        });
        Ok(r::Expr::local_column_ref(element_column))
    }

    pub(crate) fn reject_horizontal_aggregate_subquery(&self, span: Span) -> Result<()> {
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate {
            Err(invalid!(
                span,
                "Horizontal aggregation expression must not include a subquery"
            ))
        } else {
            Ok(())
        }
    }
}
