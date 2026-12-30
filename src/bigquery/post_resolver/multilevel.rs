use super::*;

/// The multi-level aggregation BigQuery cannot rewrite, which it reports only after every
/// other query rule.
#[derive(Default)]
pub(super) struct Rewrites {
    subquery: bool,
    /// The first call's error.
    rewrite: Option<String>,
    grouping_sets: bool,
    over_a_pattern_variable: bool,
}

impl Rewrites {
    pub(super) fn observe_call(&mut self, call: &r::AggregateCall) {
        let Some(grouping) = &call.multi_level else {
            return;
        };
        self.subquery |= (grouping.group_by_list.iter()).any(|column| has_subquery(&column.expr));
        if self.rewrite.is_none() {
            self.rewrite = rewrite_restriction(call);
        }
    }

    pub(super) fn observe_scan(&mut self, scan: &r::Scan) {
        self.grouping_sets |= has_grouping_sets(scan);
        self.over_a_pattern_variable |= ranges_over_a_pattern_variable(scan);
    }

    pub(super) fn raise(self) -> Result<()> {
        if self.subquery {
            reject!("Subquery in unsupported location: GroupRowsScan.");
        }
        reject_if(self.rewrite)?;
        if self.grouping_sets {
            reject!(
                "Multil-level aggregation cannot be used together with GROUPING SETS/ROLLUP/CUBE."
            );
        }
        if self.over_a_pattern_variable {
            return Err(Error::unsupported(
                "a multi-level aggregate in MATCH_RECOGNIZE MEASURES that ranges over a pattern \
                 variable (real BigQuery answers internal error 80038528 to a dry run and \
                 jobInternalError to execution)",
            ));
        }
        Ok(())
    }
}

pub(super) fn unsupported_form(call: &r::AggregateCall) -> Result<()> {
    let Some(grouping) = &call.multi_level else {
        return Ok(());
    };
    let name = call.function.called_name(call.alias);
    if grouping.aggregate_list.is_empty() {
        reject!(
            "Function {name} has empty aggregate function list. This is not supported in \
             multi-level aggregation."
        );
    }
    if grouping.having_expr.is_some() {
        reject!(
            "Function {name} has both having expression and group by list. This is not supported \
             in multi-level aggregation."
        );
    }
    let mut keys = grouping.group_by_list.iter();
    if keys.any(|key| key.column.collation.is_specified()) {
        reject!("Multi-level aggregation does not support grouping key with collation.");
    }
    Ok(())
}

fn has_subquery(expr: &r::Expr) -> bool {
    r::visit::Node::Expr(expr)
        .descendants()
        .any(|node| matches!(node.as_expr(), Some(r::Expr::SubqueryExpr(_))))
}

fn rewrite_restriction(call: &r::AggregateCall) -> Option<String> {
    let grouping = call.multi_level.as_ref()?;
    if let Some(message) = modifier_restriction(call) {
        return Some(message);
    }
    if call.where_expr.as_deref().is_some_and(has_subquery) {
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
        if inner.multi_level.is_some() || inner.args.iter().any(has_subquery) {
            return Some(non_scalar_inner_input(call));
        }
        if inner.where_expr.is_some() {
            let name = inner.function.called_name(inner.alias);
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
        let name = call.function.called_name(call.alias);
        return Some(format!(
            "The aggregate function '{name}' is using an invalid argument. In the outer aggregate \
             function, arguments must be a grouping key, the result of a nested aggregation, or a \
             constant."
        ));
    }
    None
}

fn non_scalar_inner_input(call: &r::AggregateCall) -> String {
    let name = call.function.called_name(call.alias);
    format!(
        "In multi-level aggregation, we only support at most two levels of aggregation and the \
         input to the inner aggregate function call should only contain scalar expressions. \
         Aggregate function {name} violates this requirement."
    )
}

fn modifier_restriction(call: &r::AggregateCall) -> Option<String> {
    let call = super::aggregate::call_and_unsupported_modifiers(call)?;
    Some(format!("Multi-level aggregation not supported in {call}"))
}

fn calls_agg(column: &r::ComputedColumn) -> bool {
    let call = column.expr.as_aggregate_call();
    call.is_some_and(|call| measure_rewriter::is_agg(&call.function))
}

fn is_multi_level(column: &r::ComputedColumn) -> bool {
    let call = column.expr.as_aggregate_call();
    call.is_some_and(|call| call.multi_level.is_some())
}

fn has_grouping_sets(scan: &r::Scan) -> bool {
    let r::Scan::Aggregate(scan) = scan else {
        return false;
    };
    // AGG of a measure becomes a multi-level aggregate.
    let is_one = |column| is_multi_level(column) || calls_agg(column);
    !scan.base.grouping_set_list.is_empty() && scan.base.aggregate_list.iter().any(is_one)
}

fn ranges_over_a_pattern_variable(scan: &r::Scan) -> bool {
    let r::Scan::MatchRecognize(scan) = scan else {
        return false;
    };
    scan.measure_group_list
        .iter()
        .filter(|group| group.pattern_variable_ref.is_some())
        .flat_map(|group| &group.aggregate_list)
        .any(is_multi_level)
}
