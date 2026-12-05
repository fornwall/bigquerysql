use super::*;
use crate::BuiltinFunction;

pub(super) fn pivot_expression_restrictions(nodes: &Nodes<'_>) -> Result<()> {
    for node in nodes.in_the_statement() {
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
            if let Some(message) = the_rewriters_refusal_of(call) {
                return Err(Error::product_restriction(
                    Some(pivot_expr.parse_location),
                    message,
                ));
            }
        }
    }
    Ok(())
}

fn the_rewriters_refusal_of(call: &r::AggregateCall) -> Option<String> {
    if call.collation_list.operation().is_some() {
        return Some(CLAUSE_COLLATION.to_string());
    }
    if let Some(message) = the_unsupported_aggregate_refusal_of(call) {
        return Some(message);
    }
    call.args.iter().enumerate().find_map(|(index, arg)| {
        arg.value_collation()
            .scalar_name()
            .map(|spec| argument_collation_refusal(spec, index + 1))
    })
}

fn the_unsupported_aggregate_refusal_of(call: &r::AggregateCall) -> Option<String> {
    if call.having_modifier.is_some() {
        return Some(HAVING_MODIFIER.to_string());
    }
    match call.null_handling {
        r::NullHandlingModifier::IgnoreNulls => None,
        r::NullHandlingModifier::RespectNulls => Some(RESPECT_NULLS.to_string()),
        r::NullHandlingModifier::DefaultNullHandling => {
            let crate::Function::Builtin(builtin) = call.function else {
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

fn argument_collation_refusal(spec: &str, argument: usize) -> String {
    format!(
        "Collation \"{spec}\" is not supported on argument {argument} of aggregate function in a \
         PIVOT clause"
    )
}
