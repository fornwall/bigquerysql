use super::*;
use crate::analyzer::HorizontalAggregationContext;

pub(in crate::analyzer) struct HorizontalAggregateInput {
    array: r::Expr,
    element_column: r::ResolvedColumn,
}

impl Analyzer<'_> {
    pub(super) fn resolve_horizontal_aggregate(
        &mut self,
        span: Span,
        scope: &Scope,
        modifiers: Option<&ast::CallModifiers>,
        resolve: impl FnOnce(&mut Self) -> Result<r::Expr>,
    ) -> Result<r::Expr> {
        if let Some(modifiers) = modifiers {
            let rejection = if let Some(group_by) = &modifiers.group_by {
                Some((
                    group_by.span,
                    "Horizontal aggregates do not support multi-level aggregation",
                ))
            } else if let Some(where_clause) = &modifiers.where_clause {
                Some((
                    where_clause.span,
                    "Horizontal aggregates do not support WHERE clause aggregate filtering",
                ))
            } else {
                modifiers.having.as_ref().map(|having| {
                    (
                        having.span,
                        "Horizontal aggregates do not support HAVING clause aggregate filtering",
                    )
                })
            };
            if let Some((at, message)) = rejection {
                return Err(Error::invalid_clause_argument(Some(at), message));
            }
        }
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Horizontal aggregations of horizontal aggregations are not allowed",
            ));
        }
        assert!(self.horizontal_aggregate_input.is_none());
        let saved =
            self.aggregation
                .replace(Aggregation::new(Rc::new(scope.clone()), None, Vec::new()));
        let context = ExprContext {
            allows_aggregation: true,
            horizontal_aggregation: HorizontalAggregationContext::InAggregate,
            ..self.expr_context.clone()
        };
        let result = self.in_context(context, resolve);
        let local = self
            .aggregation
            .take()
            .expect("horizontal aggregation state");
        self.aggregation = saved;
        let input = self.horizontal_aggregate_input.take();
        let call = result?;
        let Some(input) = input else {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "Horizontal aggregation without an array-typed variable is not allowed. Normal vertical aggregation is not allowed in this syntactic context",
            ));
        };
        let r::Expr::AggregateFunctionCall(aggregate) = call else {
            unreachable!("horizontal aggregate resolves an aggregate function call")
        };
        Ok(r::Expr::ArrayAggregate(Box::new(r::ArrayAggregate {
            array: input.array,
            element_column: input.element_column,
            pre_aggregate_computed_column_list: local.pre_aggregate_list,
            aggregate: r::Expr::AggregateFunctionCall(aggregate),
        })))
    }

    pub(in crate::analyzer) fn horizontal_aggregate_column(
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
        if let Some(input) = &self.horizontal_aggregate_input {
            let r::Expr::ColumnRef { column: array, .. } = &input.array else {
                unreachable!("horizontal aggregation binds an array column")
            };
            if array.id != column.id {
                return Err(Error::invalid_clause_argument(
                    Some(at),
                    format!(
                        "Horizontal aggregation on more than one array-typed variable is not allowed. First variable: {}",
                        array.name
                    ),
                ));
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
            functions::array_element_collation(expr.value_collation()),
        );
        self.horizontal_aggregate_input = Some(HorizontalAggregateInput {
            array: expr,
            element_column: element_column.clone(),
        });
        Ok(r::Expr::local_column_ref(element_column))
    }

    pub(in crate::analyzer) fn reject_horizontal_aggregate_subquery(
        &self,
        span: Span,
    ) -> Result<()> {
        if self.expr_context.horizontal_aggregation == HorizontalAggregationContext::InAggregate {
            Err(Error::invalid_clause(
                Some(span),
                "Horizontal aggregation expression must not include a subquery",
            ))
        } else {
            Ok(())
        }
    }
}
