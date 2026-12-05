use super::*;
use crate::resolved::visit::Node;

pub(super) fn struct_grouping_key_in_a_called_body(nodes: &Nodes<'_>) -> Result<()> {
    for (node, called_body) in nodes.through_called_bodies() {
        if !called_body {
            continue;
        }
        let keys = match node {
            Node::Scan(r::Scan::Aggregate(scan)) => &scan.base.group_by_list,
            Node::Scan(r::Scan::DifferentialPrivacyAggregate(scan)) => &scan.base.group_by_list,
            Node::Scan(r::Scan::AggregationThresholdAggregate(scan)) => &scan.base.group_by_list,
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => match &call.multi_level {
                Some(grouping) => &grouping.group_by_list,
                None => continue,
            },
            _ => continue,
        };
        for key in keys {
            crate::analyzer::reject_struct_group_by_key(&key.expr)?;
        }
    }
    Ok(())
}

pub(super) fn set_operation_composite_column(nodes: &Nodes<'_>) -> Result<()> {
    for node in nodes.outside_a_graph_table() {
        let Some(r::Scan::SetOperation(scan)) = node.as_scan() else {
            continue;
        };
        let Some(operation) = distinct_set_operation_phrase(scan.op_type) else {
            continue;
        };
        if let Some(column) = scan.column_list.iter().find(|c| c.ty.is_composite()) {
            return refuse(format!(
                "Type {} is not supported in {operation} operation",
                column.ty.external_name()
            ));
        }
    }
    Ok(())
}

fn distinct_set_operation_phrase(op_type: r::SetOperationType) -> Option<&'static str> {
    match op_type {
        r::SetOperationType::UnionDistinct => Some("UNION DISTINCT"),
        r::SetOperationType::IntersectDistinct | r::SetOperationType::ExceptDistinct => {
            Some("INTERSECT DISTINCT or EXCEPT DISTINCT")
        }
        r::SetOperationType::UnionAll
        | r::SetOperationType::IntersectAll
        | r::SetOperationType::ExceptAll => None,
    }
}

pub(super) fn distinct_from_then_partition_by_composite(
    nodes: &Nodes<'_>,
    folded_script: bool,
) -> Result<()> {
    let mut distinct_from = None;
    let mut partition_by = None;
    for node in nodes.outside_a_graph_table() {
        if !folded_script && distinct_from.is_none() {
            distinct_from = composite_distinct_from_argument(node);
        }
        if partition_by.is_none() {
            partition_by = composite_partition_by_column(node);
        }
    }
    if let Some((operator, ty)) = distinct_from {
        return refuse(format!(
            "{operator} can't be used with arguments of type {}",
            ty.external_name()
        ));
    }
    if let Some(ty) = partition_by {
        return refuse(format!(
            "Partitioning by expressions of type {} is unsupported",
            ty.external_name()
        ));
    }
    Ok(())
}

fn composite_distinct_from_argument(node: r::visit::Node<'_>) -> Option<(&'static str, &Type)> {
    let r::Expr::FunctionCall { function, args, .. } = node.as_expr()? else {
        return None;
    };
    let operator = match function {
        crate::Function::Builtin(crate::BuiltinFunction::InternalIsDistinctFrom) => {
            "IS DISTINCT FROM"
        }
        crate::Function::Builtin(crate::BuiltinFunction::InternalIsNotDistinctFrom) => {
            "IS NOT DISTINCT FROM"
        }
        _ => return None,
    };
    args.iter()
        .map(r::Expr::ty)
        .find(|ty| ty.is_composite())
        .map(|ty| (operator, ty))
}

fn composite_partition_by_column(node: r::visit::Node<'_>) -> Option<&Type> {
    let r::visit::Node::AnalyticFunctionGroup(group) = node else {
        return None;
    };
    group
        .partition_by
        .as_ref()?
        .partition_by_list
        .iter()
        .map(|key| &key.column.ty)
        .find(|ty| ty.is_composite())
}
