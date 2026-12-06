use super::null_order::{AGGREGATE_SITE, first_offending_key};
use super::*;
use crate::function::{BuiltinFunction, Function};

fn safe_error_name(written_alias: r::WrittenAlias, function: &Function) -> Cow<'_, str> {
    if matches!(function, Function::Builtin(builtin) if builtin.safe_error_uses_qualified_name()) {
        written_alias.echoed_name(function)
    } else {
        super::bare_echoed_name(written_alias, function)
    }
}

pub(super) fn templated_aggregate_argument(stmt: &r::Statement) -> Result<()> {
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

/// SAFE on an aggregate or analytic call, which BigQuery refuses before reading its arguments.
pub(super) fn safe_call(expr: &r::Expr) -> Result<()> {
    let (kind, function, written_alias, error_mode) = match expr {
        r::Expr::AggregateFunctionCall(call) => (
            "aggregate",
            &call.function,
            call.written_alias,
            call.error_mode,
        ),
        r::Expr::AnalyticFunctionCall(call) => (
            "analytic",
            &call.function,
            call.written_alias,
            call.error_mode,
        ),
        _ => return Ok(()),
    };
    if error_mode != r::ErrorMode::SafeErrorMode {
        return Ok(());
    }
    refuse(format!(
        "SAFE is unsupported with {kind} function {}",
        safe_error_name(written_alias, function)
    ))
}

/// The refusals of an aggregate call BigQuery checks once it has read its arguments, in its
/// order.
pub(super) fn aggregate_call(call: &r::AggregateCall, checking: Checking) -> Result<()> {
    let r::AggregateCall {
        function,
        written_alias,
        args,
        distinct,
        having_modifier,
        order_by_item_list,
        ..
    } = call;
    if let Some((name, ty)) = argument_type_without_a_sketch(function, *written_alias, args) {
        return refuse(format!(
            "Unsupported type {} for aggregate function {name}",
            ty.external_name()
        ));
    }
    if *distinct {
        composite_distinct("Aggregate functions", args)?;
    }
    if *distinct
        && let Function::Builtin(builtin) = function
        && refuses_a_distinct_modifier(*builtin)
    {
        return refuse(format!(
            "Aggregate function {} cannot be used with DISTINCT modifier.",
            builtin.sql_name()
        ));
    }
    if checking != Checking::FunctionBodyOnCall
        && let Some(offence) = first_offending_key(order_by_item_list)
    {
        return refuse(offence.refusal(AGGREGATE_SITE));
    }
    if having_modifier.is_some()
        && !matches!(function, Function::Builtin(BuiltinFunction::AnyValue))
    {
        return refuse(format!(
            "Unsupported having modifier in the aggregate function {}.",
            written_alias.echoed_name(function)
        ));
    }
    aggregate_where_restriction(call).map_or(Ok(()), refuse)
}

/// The refusals of an analytic call BigQuery checks with those of aggregate calls.
pub(super) fn analytic_call(call: &r::AnalyticCall) -> Result<()> {
    if call.distinct {
        composite_distinct("Analytic aggregate functions", &call.args)?;
    }
    if call.where_expr.is_some() {
        return refuse("WHERE clause is not supported inside Window function call");
    }
    Ok(())
}

fn aggregate_where_restriction(call: &r::AggregateCall) -> Option<String> {
    call.where_expr.as_ref()?;
    let call = call_and_unsupported_modifiers(call)?;
    Some(format!("WHERE clause not supported in {call}"))
}

pub(super) fn call_and_unsupported_modifiers(call: &r::AggregateCall) -> Option<String> {
    use crate::function::BuiltinFunction as B;
    let Function::Builtin(builtin) = call.function else {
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

fn refuses_a_distinct_modifier(builtin: BuiltinFunction) -> bool {
    use crate::function::BuiltinFunction as B;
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

fn composite_distinct(subject: &str, args: &[r::Expr]) -> Result<()> {
    match args.iter().map(r::Expr::ty).find(|ty| ty.is_composite()) {
        Some(ty) => refuse(format!(
            "{subject} with DISTINCT cannot be used with arguments of type {}",
            ty.external_name()
        )),
        None => Ok(()),
    }
}

fn argument_type_without_a_sketch<'a>(
    function: &'a Function,
    written_alias: r::WrittenAlias,
    args: &'a [r::Expr],
) -> Option<(Cow<'a, str>, &'a Type)> {
    use crate::function::BuiltinFunction as B;
    let Function::Builtin(builtin) = function else {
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
