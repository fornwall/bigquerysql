use super::liveness::{Liveness, Location};
use super::walk::{CalledFunctions, called_body};
use super::*;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::Node;

/// DISTINCT on an analytic function that does not support it.
pub(super) fn distinct_modifier(call: &r::AnalyticCall) -> Result<()> {
    use BuiltinFunction as B;
    let takes_distinct = matches!(
        call.function,
        Function::Builtin(B::AnyValue | B::Avg | B::Count | B::Max | B::Min | B::Sum)
    );
    if !call.distinct || takes_distinct {
        return Ok(());
    }
    Err(invalid!(
        "Analytic function {} does not support DISTINCT.",
        super::bare_called_name(&call.function, call.alias)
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
    Err(invalid!(
        "Analytic function {} does not support IGNORE NULLS or RESPECT NULLS.",
        super::bare_called_name(&call.function, call.alias)
    ))
}

/// A function over all rows with a partitioned window.
pub(super) fn partitioned_window(
    call: &r::AnalyticCall,
    group: &r::AnalyticFunctionGroup,
) -> Result<()> {
    let window = match &call.function {
        Function::Builtin(builtin) => builtin.window(),
        Function::UserDefined(function) => function.window(),
    };
    if group.partition_by.is_some() && window.is_some_and(|window| !window.partitioning) {
        let name = call.function.name();
        reject!("non-empty OVER() clause is disallowed for function '{name}'");
    }
    Ok(())
}

/// A RANGE frame over a window ordered with its nulls on the unsupported side.
pub(super) fn range_null_order(
    call: &r::AnalyticCall,
    group: &r::AnalyticFunctionGroup,
) -> Result<()> {
    match (&call.window_frame, &group.order_by) {
        (Some(frame), Some(ordering)) if frame.unit == ast::FrameUnit::Range => {
            let clause = "RANGE clauses of analytic functions";
            aggregate::null_order(&ordering.order_by_item_list, clause)
        }
        _ => Ok(()),
    }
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
        r::Expr::Parameter { binding, .. } => options.query_parameters.value(binding)?,
        count => count.as_literal()?,
    };
    match value {
        r::Value::Null => Some(false),
        r::Value::Int64(count) => Some(*count >= 0),
        _ => None,
    }
}

/// Checks the counts of the IS_FIRST calls whose result `stmt` reads, also those in the bodies of
/// the functions that it calls.
pub(super) fn is_first_count(stmt: &r::Statement, options: &crate::AnalyzeOptions) -> Result<()> {
    let mut functions = CalledFunctions::new();
    let mut unread = vec![vec![Node::Statement(stmt)]];
    let mut is_unknown = false;
    while let Some(roots) = unread.pop() {
        let mut counts = Vec::new();
        let mut calls = Vec::new();
        let liveness = Liveness::of_roots(&roots, &mut |node, ancestors| {
            let Some(expr) = node.as_expr() else { return };
            if let Some(call) = expr.as_analytic_call() {
                let is_valid = is_first_count_is_valid(call, options);
                if is_valid != Some(true) {
                    counts.push((Location::of(ancestors), is_valid));
                }
            } else if expr.user_defined_function().is_some() {
                calls.push((Location::of(ancestors), expr));
            }
        });
        counts.retain(|(location, _)| liveness.reads(location));
        if counts.iter().any(|(_, is_valid)| *is_valid == Some(false)) {
            reject!("The argument to the function is_first() cannot be null or negative");
        }
        is_unknown |= !counts.is_empty();
        calls.retain(|(location, _)| liveness.reads(location));
        for (_, call) in calls {
            unread.extend(called_body(call, &mut functions).map(Iterator::collect));
        }
    }
    if is_unknown {
        return Err(Error::unsupported(
            "the NULL or negative IS_FIRST count check of an unevaluated argument",
        ));
    }
    Ok(())
}
