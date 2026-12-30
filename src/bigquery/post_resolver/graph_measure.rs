use super::*;

pub(super) fn definitions(stmt: &r::Statement) -> Result<()> {
    if !matches!(stmt, S::CreatePropertyGraph(_)) {
        return Ok(());
    }
    for node in nodes_except_options(Node::Statement(stmt)) {
        let Node::GraphPropertyDefinition(definition) = node else {
            continue;
        };
        if !definition.is_measure {
            continue;
        }
        let mut references_property = false;
        for node in nodes_except_options(Node::Expr(&definition.expr)) {
            match node.as_expr() {
                Some(r::Expr::CatalogColumnRef { .. }) => references_property = true,
                Some(r::Expr::AggregateFunctionCall(call)) => {
                    if call.multi_level.is_some() {
                        reject!("GROUP BY is not allowed in a measure expression in BigQuery.");
                    }
                    if call.distinct
                        && let Some(ty) = call
                            .args
                            .iter()
                            .map(r::Expr::ty)
                            .find(|ty| ty.is_composite())
                    {
                        reject!(
                            "Measure '{}' cannot be used in a query: aggregate functions with \
                             DISTINCT do not support arguments of type {ty}.",
                            definition.property_declaration_name
                        );
                    }
                    match &call.function {
                        Function::Builtin(
                            B::Sum | B::Avg | B::Count | B::Min | B::Max | B::Agg,
                        ) => {}
                        Function::Builtin(B::InternalCountStar) => reject!(
                            "COUNT(*) is not allowed in a measure expression in BigQuery. Please \
                             specify a column, e.g., COUNT(<column_name>)."
                        ),
                        function => reject!(
                            "Aggregate function {} is not allowed in a measure expression in \
                             BigQuery.",
                            bare_function_name(&function.called_name(call.alias)).to_lower()
                        ),
                    }
                }
                _ => {}
            }
        }
        if !references_property {
            reject!(
                "Invalid measure expression '{}'. A measure expression must contain at least one \
                 aggregate function referencing a graph property.",
                definition.property_declaration_name
            );
        }
    }
    Ok(())
}
