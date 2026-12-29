use super::*;
use crate::error::Span;
use crate::function::BuiltinFunction as B;

const CLAUSE_COLLATION: &str = "Collation is not supported in a PIVOT clause yet";

pub(super) fn pivot_expression_restrictions(stmt: &r::Statement) -> Result<()> {
    for node in nodes_except_options(r::visit::Node::Statement(stmt)) {
        let Some(r::Scan::Pivot(pivot)) = node.as_scan() else {
            continue;
        };
        if pivot.for_expr.expr.value_collation().is_specified() {
            reject!(pivot.for_expr.parse_location, "{CLAUSE_COLLATION}");
        }
        for pivot_expr in &pivot.pivot_expr_list {
            let Some(call) = pivot_expr.expr.as_aggregate_call() else {
                continue;
            };
            pivot_expression(call, pivot_expr.parse_location)?;
        }
    }
    Ok(())
}

fn pivot_expression(call: &r::AggregateCall, span: Span) -> Result<()> {
    if call.collation_list.operation().is_some() {
        reject!(span, "{CLAUSE_COLLATION}");
    }
    if call.having_modifier.is_some() {
        reject!(
            span,
            "Use of HAVING inside an aggregate function used as a PIVOT expression is not \
             supported"
        );
    }
    if call.null_handling == r::NullHandlingModifier::RespectNulls {
        reject!(
            span,
            "Use of RESPECT NULLS in aggregate function used as a PIVOT expression is not \
             supported"
        );
    }
    if call.null_handling == r::NullHandlingModifier::DefaultNullHandling
        && let Function::Builtin(builtin) = call.function
        && let Some((printed_name, way_out)) = match builtin {
            B::ArrayAgg => Some(("ARRAY_AGG", " unless IGNORE NULLS is specified")),
            B::ApproxTopCount => Some(("APPROX_TOP_COUNT", "")),
            B::ApproxTopSum => Some(("APPROX_TOP_SUM", "")),
            B::MaxBy => Some(("BIGQUERYGOOGLESQL:MAX_BY", "")),
            B::MinBy => Some(("BIGQUERYGOOGLESQL:MIN_BY", "")),
            _ => None,
        }
    {
        reject!(
            span,
            "Use of aggregate function {printed_name} as PIVOT expression is not \
             supported{way_out}"
        );
    }
    for (at, argument) in call.args.iter().enumerate() {
        // Those of a STRUCT's fields and an ARRAY's element included.
        let collation = argument.value_collation();
        if collation.is_specified() {
            reject!(
                span,
                "Collation {} is not supported on argument {} of aggregate function in a PIVOT \
                 clause",
                crate::analyzer::collation_debug(&collation),
                at + 1
            );
        }
    }
    Ok(())
}
