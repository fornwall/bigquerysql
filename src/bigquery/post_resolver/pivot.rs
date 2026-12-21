use super::*;
use crate::function::{BuiltinFunction, Function};

pub(super) fn pivot_expression_restrictions(stmt: &r::Statement) -> Result<()> {
    for node in nodes_except_options(r::visit::Node::Statement(stmt)) {
        let Some(r::Scan::Pivot(pivot)) = node.as_scan() else {
            continue;
        };
        if pivot.for_expr.expr.value_collation().is_specified() {
            return Err(Error::product_restriction(
                Some(pivot.for_expr.parse_location),
                CLAUSE_COLLATION,
            ));
        }
        for pivot_expr in &pivot.pivot_expr_list {
            let Some(call) = pivot_expr.expr.as_aggregate_call() else {
                continue;
            };
            if let Some(message) = rewriter_rejection(call) {
                return Err(Error::product_restriction(
                    Some(pivot_expr.parse_location),
                    message,
                ));
            }
        }
    }
    Ok(())
}

fn rewriter_rejection(call: &r::AggregateCall) -> Option<String> {
    if call.collation_list.operation().is_some() {
        return Some(CLAUSE_COLLATION.to_string());
    }
    if let Some(message) = unsupported_aggregate_rejection(call) {
        return Some(message);
    }
    call.args.iter().enumerate().find_map(|(index, arg)| {
        let collation = arg.value_collation();
        collation
            .is_specified()
            .then(|| argument_collation_rejection(&collation, index + 1))
    })
}

fn unsupported_aggregate_rejection(call: &r::AggregateCall) -> Option<String> {
    if call.having_modifier.is_some() {
        return Some(HAVING_MODIFIER.to_string());
    }
    match call.null_handling {
        r::NullHandlingModifier::IgnoreNulls => None,
        r::NullHandlingModifier::RespectNulls => Some(RESPECT_NULLS.to_string()),
        r::NullHandlingModifier::DefaultNullHandling => {
            let Function::Builtin(builtin) = call.function else {
                return None;
            };
            let (printed_name, way_out) = match builtin {
                BuiltinFunction::ArrayAgg => ("ARRAY_AGG", " unless IGNORE NULLS is specified"),
                BuiltinFunction::ApproxTopCount => ("APPROX_TOP_COUNT", ""),
                BuiltinFunction::ApproxTopSum => ("APPROX_TOP_SUM", ""),
                BuiltinFunction::MaxBy => ("BIGQUERYGOOGLESQL:MAX_BY", ""),
                BuiltinFunction::MinBy => ("BIGQUERYGOOGLESQL:MIN_BY", ""),
                _ => return None,
            };
            Some(format!(
                "Use of aggregate function {printed_name} as PIVOT expression is not supported{way_out}"
            ))
        }
    }
}

const CLAUSE_COLLATION: &str = "Collation is not supported in a PIVOT clause yet";

const HAVING_MODIFIER: &str =
    "Use of HAVING inside an aggregate function used as a PIVOT expression is not supported";

const RESPECT_NULLS: &str =
    "Use of RESPECT NULLS in aggregate function used as a PIVOT expression is not supported";

/// Names any collation the argument carries, a STRUCT field's or an ARRAY element's included.
fn argument_collation_rejection(collation: &crate::types::Collation, argument: usize) -> String {
    format!(
        "Collation {} is not supported on argument {argument} of aggregate function in a PIVOT \
         clause",
        crate::analyzer::collation_debug(collation)
    )
}
