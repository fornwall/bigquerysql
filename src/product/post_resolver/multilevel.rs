use super::*;

pub(super) fn shape_restriction(call: &r::AggregateCall) -> Option<String> {
    let grouping = call.multi_level.as_ref()?;
    let name = call.written_alias.echoed_name(&call.function);
    if grouping.aggregate_list.is_empty() {
        return Some(format!(
            "Function {name} has empty aggregate function list. This is not supported in \
             multi-level aggregation."
        ));
    }
    if grouping.having_expr.is_some() {
        return Some(format!(
            "Function {name} has both having expression and group by list. This is not \
             supported in multi-level aggregation."
        ));
    }
    grouping
        .group_by_list
        .iter()
        .any(|key| key.column.collation.is_specified())
        .then(|| "Multi-level aggregation does not support grouping key with collation.".into())
}

pub(super) fn has_input_subquery(call: &r::AggregateCall) -> bool {
    let Some(grouping) = &call.multi_level else {
        return false;
    };
    grouping
        .group_by_list
        .iter()
        .any(|column| has_subquery(&column.expr))
}

fn has_subquery(expr: &r::Expr) -> bool {
    r::visit::Node::Expr(expr)
        .descendants()
        .any(|node| matches!(node.as_expr(), Some(r::Expr::SubqueryExpr(_))))
}

pub(super) fn rewrite_restriction(
    call: &r::AggregateCall,
    nesting_is_never_checked: bool,
) -> Option<String> {
    let grouping = call.multi_level.as_ref()?;
    if let Some(message) = modifier_restriction(call) {
        return Some(message);
    }
    if !nesting_is_never_checked && call.where_expr.as_deref().is_some_and(has_subquery) {
        return Some(non_scalar_inner_input(call));
    }
    for computed in &grouping.aggregate_list {
        let inner = computed
            .expr
            .as_aggregate_call()
            .expect("aggregate grouping holds only resolved aggregate calls");
        if let Some(message) = modifier_restriction(inner) {
            return Some(message);
        }
        if !nesting_is_never_checked
            && (inner.multi_level.is_some() || inner.args.iter().any(has_subquery))
        {
            return Some(non_scalar_inner_input(call));
        }
        if inner.where_expr.is_some() {
            let name = inner.written_alias.echoed_name(&inner.function);
            return Some(format!(
                "inner aggregate function {name} does not support WHERE clause."
            ));
        }
    }
    if call.args.iter().any(|arg| {
        r::visit::Node::Expr(arg).descendants().any(|node| {
            matches!(
                node.as_expr(),
                Some(
                    r::Expr::SubqueryExpr(_)
                        | r::Expr::ColumnRef {
                            is_correlated: true,
                            ..
                        }
                )
            )
        })
    }) {
        let name = call.written_alias.echoed_name(&call.function);
        return Some(format!(
            "The aggregate function '{name}' is using an invalid argument. In the outer \
             aggregate function, arguments must be a grouping key, the result of a nested \
             aggregation, or a constant."
        ));
    }
    None
}

fn non_scalar_inner_input(call: &r::AggregateCall) -> String {
    let name = call.written_alias.echoed_name(&call.function);
    format!(
        "In multi-level aggregation, we only support at most two levels of aggregation \
         and the input to the inner aggregate function call should only contain scalar \
         expressions. Aggregate function {name} violates this requirement."
    )
}

fn modifier_restriction(call: &r::AggregateCall) -> Option<String> {
    let call = super::aggregate::call_and_unsupported_modifiers(call)?;
    Some(format!("Multi-level aggregation not supported in {call}"))
}

pub(super) fn has_grouping_sets(scan: &r::Scan) -> bool {
    let r::Scan::Aggregate(scan) = scan else {
        return false;
    };
    !scan.base.grouping_set_list.is_empty()
        && scan.base.aggregate_list.iter().any(|column| {
            column
                .expr
                .as_aggregate_call()
                .is_some_and(|call| call.multi_level.is_some())
        })
}

pub(super) fn ranges_over_a_pattern_variable(scan: &r::Scan) -> bool {
    let r::Scan::MatchRecognize(scan) = scan else {
        return false;
    };
    scan.measure_group_list
        .iter()
        .filter(|group| group.pattern_variable_ref.is_some())
        .flat_map(|group| &group.aggregate_list)
        .any(|column| {
            column
                .expr
                .as_aggregate_call()
                .is_some_and(|call| call.multi_level.is_some())
        })
}
