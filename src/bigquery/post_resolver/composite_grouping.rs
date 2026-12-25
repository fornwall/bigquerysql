use super::*;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::Node;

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
    let composite = scan.column_list.iter().find(|c| c.ty.is_composite());
    reject_if(composite.map(|column| {
        format!(
            "Type {} is not supported in {operation} operation",
            column.ty.external_name()
        )
    }))
}

/// `IS [NOT] DISTINCT FROM` between composite values, which BigQuery rejects once it has read
/// the arguments.
pub(super) fn distinct_from_composite(expr: &r::Expr) -> Result<()> {
    let r::Expr::FunctionCall { function, args, .. } = expr else {
        return Ok(());
    };
    let operator = match function {
        Function::Builtin(BuiltinFunction::InternalIsDistinctFrom) => "IS DISTINCT FROM",
        Function::Builtin(BuiltinFunction::InternalIsNotDistinctFrom) => "IS NOT DISTINCT FROM",
        _ => return Ok(()),
    };
    compared_composite(operator, args.iter())
}

/// A PIVOT over a composite value, which BigQuery compares with `IS NOT DISTINCT FROM`.
pub(super) fn pivot_by_composite(pivot: &r::PivotScan) -> Result<()> {
    compared_composite("IS NOT DISTINCT FROM", [&pivot.for_expr.expr])
}

fn compared_composite<'a>(
    operator: &str,
    args: impl IntoIterator<Item = &'a r::Expr>,
) -> Result<()> {
    let mut types = args.into_iter().map(r::Expr::ty);
    reject_if(types.find(|ty| ty.is_composite()).map(|ty| {
        format!(
            "{operator} can't be used with arguments of type {}",
            ty.external_name()
        )
    }))
}

/// A window partitioned by a composite value, which BigQuery rejects before reading the
/// window's functions.
pub(super) fn partition_by_composite(group: &r::AnalyticFunctionGroup) -> Result<()> {
    let composite = group.partition_by.as_ref().and_then(|partitioning| {
        partitioning
            .partition_by_list
            .iter()
            .map(|key| &key.column.ty)
            .find(|ty| ty.is_composite())
    });
    reject_if(composite.map(|ty| {
        format!(
            "Partitioning by expressions of type {} is unsupported",
            ty.external_name()
        )
    }))
}
