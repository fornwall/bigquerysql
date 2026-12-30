use super::*;
use crate::function::{BuiltinFunction, Function};

fn safe_error_name(function: &Function, alias: Option<u8>) -> Cow<'_, str> {
    if matches!(function, Function::Builtin(builtin) if builtin.has_sql_group()) {
        function.called_name(alias)
    } else {
        super::bare_called_name(function, alias)
    }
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
    Err(invalid!(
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
    let is_percentile =
        Function::Builtin(BuiltinFunction::InternalDifferentialPrivacyPercentileCont);
    if *function == is_percentile
        && (args.get(2)).is_none_or(|bounds| bounds.as_literal() == Some(&r::Value::Null))
    {
        reject!(
            "Percentile parameter and contribution_bounds_per_row are expected for differential \
             privacy PERCENTILE_CONT."
        );
    }
    if let Some((name, ty)) = unsupported_sketch_argument(function, *alias, args) {
        reject!("Unsupported type {ty} for aggregate function {name}");
    }
    if *distinct {
        composite_distinct("Aggregate functions", args)?;
    }
    if *distinct
        && let Function::Builtin(builtin) = function
        && is_kll_sketch(*builtin)
    {
        reject!(
            "Aggregate function {} cannot be used with DISTINCT modifier.",
            builtin.sql_name()
        );
    }
    null_order(order_by_item_list, "aggregate functions")?;
    if *null_handling != r::NullHandlingModifier::DefaultNullHandling
        && let Function::Builtin(
            percentile @ (BuiltinFunction::PercentileCont | BuiltinFunction::PercentileDisc),
        ) = function
    {
        reject!(
            "Function {} does not support IGNORE NULLS or RESPECT NULLS.",
            percentile.name()
        );
    }
    if having_modifier.is_some()
        && !matches!(function, Function::Builtin(BuiltinFunction::AnyValue))
    {
        reject!(
            "Unsupported having modifier in the aggregate function {}.",
            function.called_name(*alias)
        );
    }
    if call.where_expr.is_some()
        && let Some(call) = call_and_unsupported_modifiers(call)
    {
        reject!("WHERE clause not supported in {call}");
    }
    Ok(())
}

/// Refuses NULLS LAST ascending and NULLS FIRST descending, which BigQuery does not support in
/// `clause`.
pub(super) fn null_order(items: &[r::OrderByItem], clause: &str) -> Result<()> {
    for item in items {
        let (null_order, direction) = match (item.is_descending, item.null_order) {
            (false, r::NullOrderMode::NullsLast) => ("NULLS LAST", "ascending"),
            (true, r::NullOrderMode::NullsFirst) => ("NULLS FIRST", "descending"),
            (false, r::NullOrderMode::NullsFirst | r::NullOrderMode::Unspecified)
            | (true, r::NullOrderMode::NullsLast | r::NullOrderMode::Unspecified) => continue,
        };
        reject!("{null_order} not supported with {direction} sort order in {clause}.");
    }
    Ok(())
}

/// BigQuery resolves `BIT_AND(x, mode => 'PAD')` over `BYTES` but computes no mode, not even
/// the default one spelled out.
fn bitwise_mode(function: &Function, args: &[r::Expr]) -> Result<()> {
    match function {
        Function::Builtin(
            builtin @ (BuiltinFunction::BitAnd | BuiltinFunction::BitOr | BuiltinFunction::BitXor),
        ) if args.len() > 1 => Err(invalid!(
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
        reject!("WHERE clause is not supported inside Window function call");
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
    let has_no_filter = matches!(
        builtin,
        B::ApproxTopCount
            | B::ApproxTopSum
            | B::HllCountInit
            | B::HllCountMerge
            | B::HllCountMergePartial
    ) || is_kll_sketch(builtin);
    let reason = if has_no_filter {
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
                B::MaxBy => Some(ast::HavingModifierKind::Max),
                B::MinBy => Some(ast::HavingModifierKind::Min),
                _ => None,
            });
        let having = having.map(|kind| format!("HAVING {}", kind.label()));
        modifiers.extend(having.as_deref());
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

/// Whether `builtin` makes or merges sketches of quantiles.
fn is_kll_sketch(builtin: BuiltinFunction) -> bool {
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

/// What an aggregate calls the type of a composite value. A graph path is one.
fn composite_name(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::GraphPath(_) => Some("STRUCT"),
        ty => ty.is_composite().then(|| ty.external_name()),
    }
}

fn composite_distinct(subject: &str, args: &[r::Expr]) -> Result<()> {
    let composite = args.iter().find_map(|arg| composite_name(arg.ty()));
    reject_if(
        composite.map(|ty| {
            format!("{subject} with DISTINCT cannot be used with arguments of type {ty}")
        }),
    )
}

fn unsupported_sketch_argument<'a>(
    function: &'a Function,
    alias: Option<u8>,
    args: &'a [r::Expr],
) -> Option<(Cow<'a, str>, &'static str)> {
    use crate::function::BuiltinFunction as B;
    let Function::Builtin(builtin) = function else {
        return None;
    };
    let ty = args.first()?.ty();
    match builtin {
        B::ApproxQuantiles if *ty == Type::Interval => {
            Some((function.called_name(alias), ty.external_name()))
        }
        B::ApproxCountDistinct | B::ApproxTopCount | B::ApproxTopSum => {
            composite_name(ty).map(|ty| (Cow::Owned(builtin.sql_name()), ty))
        }
        _ => None,
    }
}
