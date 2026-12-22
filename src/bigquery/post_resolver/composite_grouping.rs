use super::*;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::Node;

pub(super) fn called_body_struct_grouping_key(stmt: &r::Statement) -> Result<()> {
    for (node, called_body) in nodes_through_called_bodies(stmt) {
        if !called_body {
            continue;
        }
        let keys = match node {
            Node::Scan(scan) => match scan.aggregate_base() {
                Some(base) => &base.group_by_list,
                None => continue,
            },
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

/// How many of a set operation's inputs BigQuery reads before it checks the column types: all
/// of a UNION's, the first of an INTERSECT's or EXCEPT's; `None` for an ALL set operation,
/// whose columns it never checks.
pub(super) fn inputs_before_column_check(scan: &r::SetOperationScan) -> Option<usize> {
    match scan.op_type {
        r::SetOperationType::UnionDistinct => Some(scan.input_item_list.len()),
        r::SetOperationType::IntersectDistinct | r::SetOperationType::ExceptDistinct => Some(1),
        r::SetOperationType::UnionAll
        | r::SetOperationType::IntersectAll
        | r::SetOperationType::ExceptAll => None,
    }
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
