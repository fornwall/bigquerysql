use super::liveness::{Location, Reads};
use super::null_order::unsupported_null_order;
use super::*;
use crate::function::{BuiltinFunction, Function};

/// DISTINCT on an analytic function that does not support it.
pub(super) fn distinct_modifier(call: &r::AnalyticCall) -> Result<()> {
    const DISTINCT_OVER_ALLOWED: [&str; 6] = ["any_value", "avg", "count", "max", "min", "sum"];
    if !call.distinct || DISTINCT_OVER_ALLOWED.contains(&call.function.name().as_ref()) {
        return Ok(());
    }
    reject(format!(
        "Analytic function {} does not support DISTINCT.",
        super::bare_echoed_name(call.written_alias, &call.function)
    ))
}

/// IGNORE NULLS or RESPECT NULLS over a window on ARRAY_AGG or APPROX_QUANTILES, the
/// aggregates the resolver allows the modifier on for their aggregate form.
pub(super) fn null_handling_modifier(call: &r::AnalyticCall) -> Result<()> {
    if call.null_handling == r::NullHandlingModifier::DefaultNullHandling
        || !matches!(
            call.function,
            Function::Builtin(BuiltinFunction::ArrayAgg | BuiltinFunction::ApproxQuantiles)
        )
    {
        return Ok(());
    }
    reject(format!(
        "Analytic function {} does not support IGNORE NULLS or RESPECT NULLS.",
        super::bare_echoed_name(call.written_alias, &call.function)
    ))
}

/// TF_IDF over a partitioned window.
pub(super) fn tf_idf_window(
    call: &r::AnalyticCall,
    group: &r::AnalyticFunctionGroup,
) -> Result<()> {
    if call.function == Function::Builtin(BuiltinFunction::TfIdf) && group.partition_by.is_some() {
        return reject("non-empty OVER() clause is disallowed for function 'tf_idf'");
    }
    Ok(())
}

/// A RANGE frame over a window ordered with its nulls on the unsupported side.
pub(super) fn range_null_order(
    call: &r::AnalyticCall,
    group: &r::AnalyticFunctionGroup,
) -> Result<()> {
    if call
        .window_frame
        .as_ref()
        .is_some_and(|frame| frame.unit == r::FrameUnit::Range)
        && let Some(ordering) = &group.order_by
        && let Some(message) = unsupported_null_order(
            &ordering.order_by_item_list,
            "RANGE clauses of analytic functions",
        )
    {
        return reject(message);
    }
    Ok(())
}

/// Whether the count of an IS_FIRST call is valid, neither NULL nor negative; `None` if its
/// value is not known.
pub(super) fn is_first_count_is_valid(
    call: &r::AnalyticCall,
    options: &crate::AnalyzeOptions,
) -> Option<bool> {
    if call.function != Function::Builtin(BuiltinFunction::IsFirst) {
        return Some(true);
    }
    let value = match call.args.first()? {
        r::Expr::Parameter { binding, .. } => options.query_parameter_value(binding)?,
        r::Expr::Literal { value, .. } => value,
        _ => return None,
    };
    match value {
        r::Value::Null => Some(false),
        r::Value::Int64(count) => Some(*count >= 0),
        _ => None,
    }
}

pub(super) fn is_first_count_on_a_read_column(
    stmt: &r::Statement,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let mut calls = Vec::new();
    let reads = Reads::walk(stmt, |node, ancestors| {
        if let Some(call) = node.as_expr().and_then(r::Expr::as_analytic_call) {
            let is_valid = is_first_count_is_valid(call, options);
            if is_valid != Some(true) {
                calls.push((Location::of(ancestors), is_valid));
            }
        }
    });
    let liveness = reads.liveness(stmt);
    calls.retain(|(location, _)| !liveness.surely_ignores(location));
    if calls.is_empty() {
        return Ok(());
    }
    if calls
        .iter()
        .any(|(location, is_valid)| *is_valid == Some(false) && liveness.surely_reads(location))
    {
        return reject("The argument to the function is_first() cannot be null or negative");
    }
    Err(Error::unsupported(
        "the NULL or negative IS_FIRST count check of an unevaluated argument, or of a call in a WITH query or computed column the statement may never read",
    ))
}
