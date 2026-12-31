use super::*;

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
        if let Some(modifiers) = call.modifiers {
            let group_by = modifiers.group_by.as_ref().map(|it| it.span);
            let filter = modifiers.where_clause.as_ref().map(|it| it.span);
            let clauses = [
                (group_by, "multi-level aggregation"),
                (filter, "WHERE clause aggregate filtering"),
            ];
            for (at, what) in clauses {
                if at.is_some() {
                    reject!(at, "Horizontal aggregates do not support {what}");
                }
            }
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
        let aggregate = result?;
        let Some(HorizontalAggregateInput {
            array,
            element_column,
        }) = input
        else {
            reject!(
                span,
                "Horizontal aggregation without an array-typed variable is not allowed. Normal \
                 vertical aggregation is not allowed in this syntactic context"
            );
        };
        Ok(r::Expr::ArrayAggregate(Box::new(r::ArrayAggregate {
            array,
            element_column,
            pre_aggregate_computed_column_list: own.pre_aggregate_list,
            aggregate,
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
        let (r::Expr::ColumnRef { column, .. }, Type::Array(element_type)) = (&expr, expr.ty())
        else {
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
        let producer = "$horizontal_aggregate";
        let element_type = (**element_type).clone();
        let element_column = self.new_column(producer, Arc::clone(&column.name), element_type);
        self.block.horizontal_input = Some(HorizontalAggregateInput {
            array: expr,
            element_column: element_column.clone(),
        });
        Ok(r::Expr::local_column_ref(element_column))
    }

    pub(crate) fn reject_horizontal_aggregate_subquery(&self, span: Span) -> Result<()> {
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate {
            reject!(
                span,
                "Horizontal aggregation expression must not include a subquery"
            );
        }
        Ok(())
    }
}
