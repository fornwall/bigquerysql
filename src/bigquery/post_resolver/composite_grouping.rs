use super::*;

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
    match composite(scan.column_list.iter().map(|column| &column.ty)) {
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
    match composite(args.iter().map(r::Expr::ty)) {
        Some(ty) => reject!("{operator} can't be used with arguments of type {ty}"),
        None => Ok(()),
    }
}

/// A window partitioned by a composite value, which BigQuery rejects before reading the
/// window's functions.
pub(super) fn partition_by_composite(group: &r::AnalyticFunctionGroup) -> Result<()> {
    let Some(partitioning) = &group.partition_by else {
        return Ok(());
    };
    let keys = partitioning.partition_by_list.iter();
    match composite(keys.map(|key| &key.column.ty)) {
        Some(ty) => reject!("Partitioning by expressions of type {ty} is unsupported"),
        None => Ok(()),
    }
}

/// The name of the first type whose values have parts.
fn composite<'a>(mut types: impl Iterator<Item = &'a Type>) -> Option<&'static str> {
    let ty = types.find(|ty| ty.is_composite())?;
    Some(ty.external_name())
}
