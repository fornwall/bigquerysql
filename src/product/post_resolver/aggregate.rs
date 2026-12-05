use super::aggregation_threshold::{
    a_differential_privacy_value_bigquery_refuses, a_missing_privacy_unit_column,
    aggregation_threshold_error, an_aggregation_threshold_value_that_is_not_a_literal,
    privacy_policy_entries,
};
use super::null_order::{AGGREGATE_SITE, first_offending_key};
use super::*;
use crate::product::privacy_option::reads_a_privacy_policy;

fn safe_error_name(written_alias: r::WrittenAlias, function: &crate::Function) -> Cow<'_, str> {
    if matches!(function, crate::Function::Builtin(builtin) if builtin.safe_error_uses_qualified_name())
    {
        written_alias.echoed_name(function)
    } else {
        super::bare_echoed_name(written_alias, function)
    }
}

pub(super) fn a_templated_argument_on_an_aggregate_declaration(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(create) = stmt else {
        return Ok(());
    };
    if !create.is_aggregate
        || !create
            .signature
            .arguments
            .iter()
            .any(|argument| matches!(argument.ty, r::ScalarFunctionSignatureType::AnyType))
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        None,
        if create.create_scope == r::CreateScope::CreateTemp {
            crate::product::TEMP_AGGREGATE_FUNCTION_TEMPLATE_ARGUMENT
        } else {
            crate::product::AGGREGATE_FUNCTION_ANY_TYPE_ARGUMENT
        },
    ))
}

#[derive(Default)]
pub(super) struct MultilevelRewriteRefusals {
    subquery: bool,
    rewrite: Option<String>,
    grouping_sets: bool,
    over_a_pattern_variable: bool,
}

impl MultilevelRewriteRefusals {
    pub(super) fn raise(self) -> Result<()> {
        if self.subquery {
            return refuse("Subquery in unsupported location: GroupRowsScan.");
        }
        if let Some(message) = self.rewrite {
            return refuse(message);
        }
        if self.grouping_sets {
            return refuse(
                "Multil-level aggregation cannot be used together with GROUPING SETS/ROLLUP/CUBE.",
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

pub(super) fn aggregate_call_restrictions(
    nodes: &Nodes<'_>,
    checking: Checking,
    collected: &mut CollectedRejections,
) -> Result<MultilevelRewriteRefusals> {
    let mut safe: Option<(&str, Cow<'_, str>)> = None;
    let mut unsupported_argument_type = None;
    let mut composite_distinct = None;
    let mut distinct_modifier = None;
    let mut null_order = None;
    let mut having = None;
    let mut aggregate_where = None;
    let mut analytic_where = false;
    let mut aggregation_threshold = None;
    let mut threshold_literal = None;
    let mut privacy_unit = None;
    let mut differential_privacy_value = None;
    let mut multilevel_shape = None;
    let mut multilevel_subquery = false;
    let mut multilevel_rewrite = None;
    let mut multilevel_grouping_sets = false;
    let multilevel_over_a_pattern_variable = !matches!(
        checking,
        Checking::ViewBodyOnRead | Checking::FunctionBodyOnCall
    ) && nodes.through_called_bodies().any(|(node, _)| {
        node.as_scan()
            .is_some_and(super::multilevel::ranges_over_a_pattern_variable)
    });
    let mut policy_entries = None;
    let mut reads_a_policy = |input: &r::Scan| {
        let entries = policy_entries.get_or_insert_with(|| {
            privacy_policy_entries(nodes.through_called_bodies().map(|(node, _)| node))
        });
        reads_a_privacy_policy(input, entries)
    };
    for (node, called_body) in nodes.through_called_bodies() {
        if !called_body
            && aggregation_threshold.is_none()
            && let r::visit::Node::Scan(r::Scan::AggregationThresholdAggregate(scan)) = node
        {
            aggregation_threshold = aggregation_threshold_error(scan, reads_a_policy(&scan.input));
            threshold_literal = threshold_literal
                .or_else(|| an_aggregation_threshold_value_that_is_not_a_literal(scan));
        }
        if let r::visit::Node::Scan(r::Scan::DifferentialPrivacyAggregate(scan)) = node {
            let reads_a_policy = reads_a_policy(&scan.input);
            if !called_body {
                privacy_unit =
                    privacy_unit.or_else(|| a_missing_privacy_unit_column(scan, reads_a_policy));
            }
            if !checking.defers_a_body() {
                differential_privacy_value = differential_privacy_value.or_else(|| {
                    a_differential_privacy_value_bigquery_refuses(scan, reads_a_policy)
                });
            }
        }
        if checking == Checking::ViewBodyOnRead {
            continue;
        }
        if checking != Checking::FunctionBodyOnCall
            && let Some(scan) = node.as_scan()
        {
            multilevel_grouping_sets |= super::multilevel::has_grouping_sets(scan);
        }
        let Some(expr) = node.as_expr() else {
            continue;
        };
        match expr {
            r::Expr::AggregateFunctionCall(call) => {
                let r::AggregateCall {
                    function,
                    written_alias,
                    args,
                    distinct,
                    having_modifier,
                    order_by_item_list,
                    error_mode,
                    ..
                } = &**call;
                if checking != Checking::FunctionBodyOnCall {
                    if multilevel_shape.is_none() {
                        multilevel_shape = super::multilevel::shape_restriction(call);
                    }
                    multilevel_subquery |= super::multilevel::has_input_subquery(call);
                    if multilevel_rewrite.is_none() {
                        multilevel_rewrite = super::multilevel::rewrite_restriction(
                            call,
                            multilevel_over_a_pattern_variable,
                        );
                    }
                }
                if called_body {
                    continue;
                }
                if aggregate_where.is_none() {
                    aggregate_where = aggregate_where_restriction(call);
                }
                if safe.is_none() && *error_mode == r::ErrorMode::SafeErrorMode {
                    safe = Some(("aggregate", safe_error_name(*written_alias, function)));
                }
                if unsupported_argument_type.is_none() {
                    unsupported_argument_type = an_argument_type_the_executor_has_no_sketch_for(
                        function,
                        *written_alias,
                        args.as_slice(),
                    );
                }
                if composite_distinct.is_none() && *distinct {
                    composite_distinct = composite_argument("Aggregate functions", args.as_slice());
                }
                if distinct_modifier.is_none()
                    && *distinct
                    && let crate::Function::Builtin(builtin) = function
                    && refuses_a_distinct_modifier(*builtin)
                {
                    distinct_modifier = Some(builtin.sql_name());
                }
                if null_order.is_none() && checking != Checking::FunctionBodyOnCall {
                    null_order = first_offending_key(order_by_item_list.as_ref());
                }
                if having.is_none()
                    && having_modifier.is_some()
                    && !matches!(
                        function,
                        crate::Function::Builtin(crate::BuiltinFunction::AnyValue)
                    )
                {
                    having = Some(written_alias.echoed_name(function));
                }
            }
            r::Expr::AnalyticFunctionCall(call) => {
                let r::AnalyticCall {
                    function,
                    written_alias,
                    args,
                    distinct,
                    error_mode,
                    where_expr,
                    ..
                } = &**call;
                if called_body {
                    continue;
                }
                analytic_where |= where_expr.is_some();
                if safe.is_none() && *error_mode == r::ErrorMode::SafeErrorMode {
                    safe = Some(("analytic", safe_error_name(*written_alias, function)));
                }
                if composite_distinct.is_none() && *distinct {
                    composite_distinct =
                        composite_argument("Analytic aggregate functions", args.as_slice());
                }
            }
            _ => {}
        }
    }
    if let Some(error) = privacy_unit.or(threshold_literal) {
        return Err(error);
    }
    collected.raise_at(RejectionPriority::DifferentialPrivacyFunction)?;
    if let Some(error) = differential_privacy_value {
        return Err(error);
    }
    if let Some(message) = aggregation_threshold {
        return refuse(message);
    }
    if let Some((kind, name)) = safe {
        return refuse(format!("SAFE is unsupported with {kind} function {name}"));
    }
    if let Some((name, ty)) = unsupported_argument_type {
        return refuse(format!(
            "Unsupported type {} for aggregate function {name}",
            ty.external_name()
        ));
    }
    if let Some((subject, ty)) = composite_distinct {
        return refuse(format!(
            "{subject} with DISTINCT cannot be used with arguments of type {}",
            ty.external_name()
        ));
    }
    if let Some(name) = distinct_modifier {
        return refuse(format!(
            "Aggregate function {name} cannot be used with DISTINCT modifier."
        ));
    }
    if let Some(offence) = null_order {
        return refuse(offence.refusal(AGGREGATE_SITE));
    }
    if let Some(name) = having {
        return refuse(format!(
            "Unsupported having modifier in the aggregate function {name}."
        ));
    }
    if let Some(message) = aggregate_where {
        return refuse(message);
    }
    if let Some(message) = multilevel_shape {
        return refuse(message);
    }
    if analytic_where {
        return refuse("WHERE clause is not supported inside Window function call");
    }
    Ok(MultilevelRewriteRefusals {
        subquery: multilevel_subquery,
        rewrite: multilevel_rewrite,
        grouping_sets: multilevel_grouping_sets,
        over_a_pattern_variable: multilevel_over_a_pattern_variable,
    })
}

fn aggregate_where_restriction(call: &r::AggregateCall) -> Option<String> {
    call.where_expr.as_ref()?;
    let call = call_and_unsupported_modifiers(call)?;
    Some(format!("WHERE clause not supported in {call}"))
}

pub(super) fn call_and_unsupported_modifiers(call: &r::AggregateCall) -> Option<String> {
    use crate::BuiltinFunction as B;
    let crate::Function::Builtin(builtin) = call.function else {
        return None;
    };
    let name = match builtin {
        B::MaxBy | B::MinBy => "ANY_VALUE".to_owned(),
        _ => builtin.sql_name(),
    };
    let reason = if matches!(builtin, B::ApproxTopCount | B::ApproxTopSum) {
        String::new()
    } else if (builtin == B::ArrayAgg && call.null_handling != r::NullHandlingModifier::IgnoreNulls)
        || (builtin == B::ApproxQuantiles
            && call.null_handling == r::NullHandlingModifier::RespectNulls)
    {
        " without IGNORE NULLS behavior".to_owned()
    } else {
        let mut modifiers = Vec::new();
        let having = call
            .having_modifier
            .as_deref()
            .map(|having| having.kind)
            .or(match builtin {
                B::MaxBy => Some(r::AggregateHavingModifierKind::Max),
                B::MinBy => Some(r::AggregateHavingModifierKind::Min),
                _ => None,
            });
        if let Some(having) = having {
            modifiers.push(match having {
                r::AggregateHavingModifierKind::Max => "HAVING MAX",
                r::AggregateHavingModifierKind::Min => "HAVING MIN",
            });
        }
        if call.limit.is_some() {
            modifiers.push("LIMIT");
        }
        if !call.order_by_item_list.is_empty() {
            modifiers.push("ORDER BY");
        }
        if modifiers.is_empty() {
            return None;
        }
        format!(" with {}", modifiers.join(", "))
    };
    Some(format!("{name}{reason}"))
}

fn refuses_a_distinct_modifier(builtin: crate::BuiltinFunction) -> bool {
    use crate::BuiltinFunction as B;
    matches!(
        builtin,
        B::KllQuantilesInitInt64
            | B::KllQuantilesInitFloat64
            | B::KllQuantilesMergeInt64
            | B::KllQuantilesMergeFloat64
            | B::KllQuantilesMergePointInt64
            | B::KllQuantilesMergePointFloat64
            | B::KllQuantilesMergePartial
    )
}

fn composite_argument<'a>(
    subject: &'static str,
    args: &'a [r::Expr],
) -> Option<(&'static str, &'a Type)> {
    args.iter()
        .find(|arg| arg.ty().is_composite())
        .map(|arg| (subject, arg.ty()))
}

fn an_argument_type_the_executor_has_no_sketch_for<'a>(
    function: &'a crate::Function,
    written_alias: r::WrittenAlias,
    args: &'a [r::Expr],
) -> Option<(Cow<'a, str>, &'a Type)> {
    use crate::BuiltinFunction as B;
    let crate::Function::Builtin(builtin) = function else {
        return None;
    };
    let ty = args.first()?.ty();
    match builtin {
        B::ApproxQuantiles if *ty == Type::Interval => {
            Some((written_alias.echoed_name(function), ty))
        }
        B::ApproxCountDistinct | B::ApproxTopCount | B::ApproxTopSum
            if matches!(ty, Type::Struct(_) | Type::Array(_)) =>
        {
            Some((Cow::Owned(builtin.sql_name()), ty))
        }
        _ => None,
    }
}
