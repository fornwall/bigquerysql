use super::*;
use crate::types::Collation;

/// Rejects a declared collation that BigQuery does not support.
pub(super) fn supported(name: Option<&str>) -> Result<()> {
    check(&name.map_or_default(Collation::named))
}

fn check(collation: &Collation) -> Result<()> {
    reject_if(unsupported_name(collation).map(|name| format!("Collation '{name}' is unsupported.")))
}

/// A collation that BigQuery does not support on a column of a view or materialized view.
pub(super) fn view_columns(query: &r::QueryStmt) -> Result<()> {
    let mut outputs = query.output_columns.iter().rev();
    outputs.try_for_each(|output| of_column(&output.column))
}

/// Rejects the collation that a created column takes from its expression, if BigQuery does not
/// support it.
pub(super) fn of_column(column: &r::ResolvedColumn) -> Result<()> {
    check(&column.collation)
}

fn unsupported_name(collation: &Collation) -> Option<&str> {
    match collation {
        Collation::Children(children) => children.iter().rev().find_map(unsupported_name),
        Collation::Named(name) => Some(name),
        Collation::Unspecified | Collation::UndCi => None,
    }
}

/// Checks a call's collation before its arguments are checked, as BigQuery does: a COLLATE
/// call's spec, then a function BigQuery does not call with a collation.
pub(super) fn before_arguments(expr: &r::Expr, folded_script: bool) -> Result<()> {
    if let Some((B::Collate, args)) = expr.as_builtin_call()
        && !folded_script
        && let Some(spec) = unsupported_collate_spec(args)
    {
        reject!("Collation '{spec}' in collate function is not supported.");
    }
    let (function, collation_list) = match expr {
        r::Expr::FunctionCall {
            function,
            collation_list,
            ..
        } => (function, collation_list),
        r::Expr::AggregateFunctionCall(call) => (&call.function, &call.collation_list),
        r::Expr::AnalyticFunctionCall(call) => (&call.function, &call.collation_list),
        _ => return Ok(()),
    };
    let Function::Builtin(builtin) = *function else {
        return Ok(());
    };
    if folded_script
        && matches!(
            builtin,
            B::InternalIsDistinctFrom | B::InternalIsNotDistinctFrom
        )
    {
        return Ok(());
    }
    if let Some(reported) = name_without_collation_support(builtin)
        && let Some(collation) = collation_list.operation()
        && collation.is_specified()
    {
        reject!(
            "Function '{reported}' with collation '{}' is not supported.",
            collation.debug_string()
        );
    }
    Ok(())
}

/// ARRAY_IS_DISTINCT of collated strings, which BigQuery rejects once it has read the argument.
pub(super) fn collated_array_is_distinct(expr: &r::Expr) -> Result<()> {
    if let r::Expr::FunctionCall {
        function: Function::Builtin(B::ArrayIsDistinct),
        args,
        error_mode: r::ErrorMode::DefaultErrorMode,
        ..
    } = expr
        && args.first().is_some_and(|arg| {
            matches!(arg.ty(), Type::Array(element) if **element == Type::String)
                && arg.value_collation().is_specified()
        })
    {
        reject!("Collation is not supported by ARRAY_IS_DISTINCT function.");
    }
    Ok(())
}

fn name_without_collation_support(builtin: BuiltinFunction) -> Option<&'static str> {
    match builtin {
        B::InternalIsDistinctFrom
        | B::InternalIsNotDistinctFrom
        | B::AiAgg
        | B::ApproxCountDistinct
        | B::ArrayIncludesAll
        | B::ArrayIncludesAny
        | B::RangeBucket => Some(builtin.name()),
        B::HllCountInit => Some("init"),
        _ => None,
    }
}

fn unsupported_collate_spec(args: &[r::Expr]) -> Option<&str> {
    match args.get(1)?.as_literal() {
        Some(r::Value::String(spec)) => {
            matches!(Collation::named(spec), Collation::Named(_)).then_some(spec)
        }
        _ => unreachable!("COLLATE's pre-resolution constraint requires a string literal"),
    }
}
