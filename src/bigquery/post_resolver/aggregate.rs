use super::null_order::unsupported_null_order;
use super::*;
use crate::function::{BuiltinFunction, Function};

fn safe_error_name(function: &Function, alias: Option<u8>) -> Cow<'_, str> {
    if matches!(function, Function::Builtin(builtin) if builtin.definition().safe_qualified_name) {
        function.called_name(alias)
    } else {
        super::bare_called_name(function, alias)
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
            "User defined aggregate function does not support template argument"
        } else {
            "ANY TYPE arguments are not supported for aggregate functions"
        },
    ))
}

/// SAFE on an aggregate or analytic call, which BigQuery rejects before reading its arguments.
pub(super) fn safe_call(expr: &r::Expr) -> Result<()> {
    let (kind, function, alias, error_mode) = match expr {
        r::Expr::AggregateFunctionCall(call) => {
            ("aggregate", &call.function, call.alias, call.error_mode)
        }
        r::Expr::AnalyticFunctionCall(call) => {
            ("analytic", &call.function, call.alias, call.error_mode)
        }
        _ => return Ok(()),
    };
    if error_mode != r::ErrorMode::SafeErrorMode {
        return Ok(());
    }
    reject(format!(
        "SAFE is unsupported with {kind} function {}",
        safe_error_name(function, alias)
    ))
}

/// Checks an aggregate call in BigQuery's order, once its arguments are checked.
pub(super) fn aggregate_call(call: &r::AggregateCall) -> Result<()> {
    let r::AggregateCall {
        function,
        alias,
        args,
        distinct,
        having_modifier,
        null_handling,
        order_by_item_list,
        ..
    } = call;
    bitwise_mode(function, args)?;
    if let Some((name, ty)) = argument_type_without_a_sketch(function, *alias, args) {
        return reject(format!(
            "Unsupported type {} for aggregate function {name}",
            ty.external_name()
        ));
    }
    if *distinct {
        composite_distinct("Aggregate functions", args)?;
    }
    if *distinct
        && let Function::Builtin(builtin) = function
        && does_not_support_distinct(*builtin)
    {
        return reject(format!(
            "Aggregate function {} cannot be used with DISTINCT modifier.",
            builtin.sql_name()
        ));
    }
    if let Some(message) = unsupported_null_order(order_by_item_list, "aggregate functions") {
        return reject(message);
    }
    if *null_handling != r::NullHandlingModifier::DefaultNullHandling
        && let Function::Builtin(
            percentile @ (BuiltinFunction::PercentileCont | BuiltinFunction::PercentileDisc),
        ) = function
    {
        return reject(format!(
            "Function {} does not support IGNORE NULLS or RESPECT NULLS.",
            percentile.name()
        ));
    }
    if having_modifier.is_some()
        && !matches!(function, Function::Builtin(BuiltinFunction::AnyValue))
    {
        return reject(format!(
            "Unsupported having modifier in the aggregate function {}.",
            function.called_name(*alias)
        ));
    }
    if call.where_expr.is_some()
        && let Some(call) = call_and_unsupported_modifiers(call)
    {
        return reject(format!("WHERE clause not supported in {call}"));
    }
    Ok(())
}

/// BigQuery resolves `BIT_AND(x, mode => 'PAD')` over `BYTES` but computes no mode, not even
/// the default one spelled out.
fn bitwise_mode(function: &Function, args: &[r::Expr]) -> Result<()> {
    match function {
        Function::Builtin(
            builtin @ (BuiltinFunction::BitAnd | BuiltinFunction::BitOr | BuiltinFunction::BitXor),
        ) if args.len() > 1 => reject(format!(
            "mode argument is not supported for {} function with BYTES type",
            builtin.name()
        )),
        _ => Ok(()),
    }
}

/// Checks an analytic call where BigQuery checks an aggregate call.
pub(super) fn analytic_call(call: &r::AnalyticCall) -> Result<()> {
    bitwise_mode(&call.function, &call.args)?;
    if call.distinct {
        composite_distinct("Analytic aggregate functions", &call.args)?;
    }
    if call.where_expr.is_some() {
        return reject("WHERE clause is not supported inside Window function call");
    }
    Ok(())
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

fn does_not_support_distinct(builtin: BuiltinFunction) -> bool {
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
    let composite = args.iter().map(r::Expr::ty).find(|ty| ty.is_composite());
    reject_if(composite.map(|ty| {
        format!(
            "{subject} with DISTINCT cannot be used with arguments of type {}",
            ty.external_name()
        )
    }))
}

fn argument_type_without_a_sketch<'a>(
    function: &'a Function,
    alias: Option<u8>,
    args: &'a [r::Expr],
) -> Option<(Cow<'a, str>, &'a Type)> {
    use crate::function::BuiltinFunction as B;
    let Function::Builtin(builtin) = function else {
        return None;
    };
    let ty = args.first()?.ty();
    match builtin {
        B::ApproxQuantiles if *ty == Type::Interval => Some((function.called_name(alias), ty)),
        B::ApproxCountDistinct | B::ApproxTopCount | B::ApproxTopSum
            if matches!(ty, Type::Struct(_) | Type::Array(_)) =>
        {
            Some((Cow::Owned(builtin.sql_name()), ty))
        }
        _ => None,
    }
}
