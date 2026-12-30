use super::*;
use crate::analyzer::types::supports_grouping;

/// The keys of the element tables, and then the options of the labels and of the properties. Those
/// of the graph itself are not evaluated when it is created.
pub(super) fn declaration(
    graph: &r::CreatePropertyGraphStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if graph.is_temp {
        reject!("CREATE TEMP PROPERTY GRAPH is unsupported");
    }
    let tables = || graph.node_table_list.iter().chain(&graph.edge_table_list);
    for table in tables() {
        if let Some(column) = (table.key_list.iter()).find(|key| !supports_grouping(&key.ty)) {
            reject!(
                "Column {} of type {} cannot be used as a key for graph element table {}: graph \
                 element keys must support equality and grouping.",
                column.name,
                column.ty,
                table.alias
            );
        }
    }
    for label in &graph.label_list {
        values.check_plain_options(&label.option_list, OptionTarget::GraphLabel)?;
    }
    for property in tables().flat_map(|table| &table.property_definition_list) {
        values.check_plain_options(&property.option_list, OptionTarget::GraphProperty)?;
    }
    Ok(())
}

pub(super) fn measures(stmt: &r::Statement) -> Result<()> {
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
