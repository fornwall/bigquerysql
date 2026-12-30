use super::*;

pub(super) const NESTED_GRAPH_ELEMENT: &str =
    "Nested graph element type in struct or array are not supported yet.";

/// A STRUCT that the grouping key `key` makes, also in a function that it calls.
pub(super) fn made_struct_key(key: &r::Expr) -> Result<()> {
    if !matches!(key.ty(), Type::Struct(_)) {
        return Ok(());
    }
    let holds = |is_one: fn(&r::Expr) -> bool| {
        nodes_through_called_bodies(Node::Expr(key))
            .filter_map(|(node, _)| node.as_expr())
            .any(is_one)
    };
    let made = if holds(|expr| matches!(expr, r::Expr::MakeStruct { .. })) {
        "constructors"
    } else if holds(|expr| {
        matches!(
            expr,
            r::Expr::Literal {
                ty: Type::Struct(_),
                ..
            }
        )
    }) {
        "literals"
    } else {
        return Ok(());
    };
    reject!(
        "Struct {made} are not supported within group by keys of type {}.",
        key.ty().external_name()
    )
}

/// A grouping key that holds a graph element and is not one itself.
pub(super) fn nested_graph_element_key(key: &r::Expr) -> Result<()> {
    let nests_one =
        key.ty().find_graph_value().is_some() && !matches!(key.ty(), Type::GraphElement(_));
    reject_if(nests_one.then_some(NESTED_GRAPH_ELEMENT))
}

pub(super) fn set_operation_composite_column(scan: &r::SetOperationScan) -> Result<()> {
    let operation = match scan.op_type {
        r::SetOperationType::UnionDistinct => "UNION DISTINCT",
        r::SetOperationType::IntersectDistinct | r::SetOperationType::ExceptDistinct => {
            "INTERSECT DISTINCT or EXCEPT DISTINCT"
        }
        r::SetOperationType::UnionAll
        | r::SetOperationType::IntersectAll
        | r::SetOperationType::ExceptAll => return Ok(()),
    };
    let composite = scan.column_list.iter().find_map(|column| match column.ty {
        Type::GraphElement(_) => Some("GRAPH_ELEMENT"),
        ref ty => aggregate::composite_name(ty),
    });
    match composite {
        Some(ty) => reject!("Type {ty} is not supported in {operation} operation"),
        None => Ok(()),
    }
}

/// `IS [NOT] DISTINCT FROM` between composite values, which BigQuery rejects once it has read
/// the arguments.
pub(super) fn distinct_from_composite(expr: &r::Expr) -> Result<()> {
    match expr.as_builtin_call() {
        Some((B::InternalIsDistinctFrom, args)) => compared_composite("IS DISTINCT FROM", args),
        Some((B::InternalIsNotDistinctFrom, args)) => {
            compared_composite("IS NOT DISTINCT FROM", args)
        }
        _ => Ok(()),
    }
}

/// A PIVOT over a composite value, which BigQuery compares with `IS NOT DISTINCT FROM`.
pub(super) fn pivot_by_composite(pivot: &r::PivotScan) -> Result<()> {
    compared_composite(
        "IS NOT DISTINCT FROM",
        std::slice::from_ref(&pivot.for_expr.expr),
    )
}

fn compared_composite(operator: &str, args: &[r::Expr]) -> Result<()> {
    match args.iter().map(r::Expr::ty).find(|ty| ty.is_composite()) {
        Some(ty) => reject!(
            "{operator} can't be used with arguments of type {}",
            ty.external_name()
        ),
        None => Ok(()),
    }
}

/// A window partitioned by a composite value, which BigQuery rejects before reading the
/// window's functions.
pub(super) fn partition_by_composite(group: &r::AnalyticFunctionGroup) -> Result<()> {
    let Some(partitioning) = &group.partition_by else {
        return Ok(());
    };
    let mut keys = partitioning.partition_by_list.iter();
    match keys.find_map(|key| aggregate::composite_name(&key.column.ty)) {
        Some(ty) => reject!("Partitioning by expressions of type {ty} is unsupported"),
        None => Ok(()),
    }
}
