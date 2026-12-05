use super::liveness::{Reads, Site};
use super::null_order::{ANALYTIC_RANGE_SITE, NullOrderOffence, first_offending_key};
use super::*;
use crate::function::{BuiltinFunction, Function};

pub(super) fn analytic_distinct_null_order_then_is_first_count(
    stmt: &r::Statement,
    nodes: &Nodes<'_>,
    checking: Checking,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    const DISTINCT_OVER_ALLOWED: [&str; 6] = ["any_value", "avg", "count", "max", "min", "sum"];
    let mut distinct: Option<(&Function, r::WrittenAlias)> = None;
    let mut null_order: Option<NullOrderOffence> = None;
    let mut is_first_count = false;
    for node in nodes.in_the_statement() {
        if let Some(call) = node.as_expr().and_then(r::Expr::as_analytic_call) {
            if distinct.is_none()
                && call.distinct
                && !DISTINCT_OVER_ALLOWED.contains(&call.function.name().as_ref())
            {
                distinct = Some((&call.function, call.written_alias));
            }
            is_first_count |= checking != Checking::FunctionBodyOnCall
                && is_first_count_of(call, options) != Count::Accepted;
        }
        if null_order.is_none()
            && checking != Checking::FunctionBodyOnCall
            && let r::visit::Node::AnalyticFunctionGroup(group) = node
            && let Some(ordering) = &group.order_by
            && frames_by_range(&group.analytic_function_list)
        {
            null_order = first_offending_key(&ordering.order_by_item_list);
        }
    }
    if let Some((function, written_alias)) = distinct {
        return refuse(format!(
            "Analytic function {} does not support DISTINCT.",
            super::bare_echoed_name(written_alias, function)
        ));
    }
    if let Some(offence) = null_order {
        return refuse(offence.refusal(ANALYTIC_RANGE_SITE));
    }
    if is_first_count {
        return is_first_count_on_a_read_column(stmt, options);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Count {
    Accepted,
    Refused,
    Unknown,
}

fn is_first_count_of(call: &r::AnalyticCall, options: &crate::AnalyzeOptions) -> Count {
    if call.function != Function::Builtin(BuiltinFunction::IsFirst) {
        return Count::Accepted;
    }
    let value = match call.args.first() {
        Some(r::Expr::Parameter { binding, .. }) => options.query_parameter_value(binding),
        Some(r::Expr::Literal { value, .. }) => Some(value),
        _ => None,
    };
    match value {
        Some(r::Value::Null) => Count::Refused,
        Some(r::Value::Int64(count)) if *count < 0 => Count::Refused,
        Some(r::Value::Int64(_)) => Count::Accepted,
        _ => Count::Unknown,
    }
}

fn is_first_count_on_a_read_column(
    stmt: &r::Statement,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let mut sites = Vec::new();
    let reads = Reads::walk(stmt, |node, ancestors| {
        if let Some(call) = node.as_expr().and_then(r::Expr::as_analytic_call) {
            let count = is_first_count_of(call, options);
            if count != Count::Accepted {
                sites.push((Site::at(ancestors), count));
            }
        }
    });
    let liveness = reads.liveness(stmt);
    sites.retain(|(site, _)| !liveness.surely_ignores(site));
    if sites.is_empty() {
        return Ok(());
    }
    if sites
        .iter()
        .any(|(site, count)| *count == Count::Refused && liveness.surely_reads(site))
    {
        return refuse("The argument to the function is_first() cannot be null or negative");
    }
    Err(Error::unsupported(
        "the NULL or negative IS_FIRST count check of an unevaluated argument, or of a call in a WITH query or computed column the statement may never read",
    ))
}

fn frames_by_range(calls: &[r::ComputedColumn]) -> bool {
    calls.iter().any(|computed| {
        computed
            .expr
            .as_analytic_call()
            .and_then(|call| call.window_frame.as_ref())
            .is_some_and(|frame| frame.unit == r::FrameUnit::Range)
    })
}
