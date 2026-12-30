use super::*;
use crate::analyzer::functions::ai::unsupported_prompt_field;
use crate::ascii::AsciiCase as _;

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
    let name = function.called_name(alias);
    let name = match function {
        Function::Builtin(builtin) if builtin.has_sql_group() => &name,
        _ => bare_function_name(&name),
    };
    reject!("SAFE is unsupported with {kind} function {name}")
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
    ai_aggregate(function, args)?;
    let is_percentile = Function::Builtin(B::InternalDifferentialPrivacyPercentileCont);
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
        && let Function::Builtin(percentile @ (B::PercentileCont | B::PercentileDisc)) = function
    {
        reject!(
            "Function {} does not support IGNORE NULLS or RESPECT NULLS.",
            percentile.name()
        );
    }
    if having_modifier.is_some() && !matches!(function, Function::Builtin(B::AnyValue)) {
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

/// Checks the aggregates of a query with an aggregation threshold, and the privacy unit whose
/// distinct values BigQuery counts with them.
pub(super) fn with_threshold(scan: &r::PrivacyAggregateScan) -> Result<()> {
    for column in &scan.base.aggregate_list {
        let Some(call) = column.expr.as_aggregate_call() else {
            continue;
        };
        // An alias is refused, as `STDDEV` of `STDDEV_SAMP`.
        let is_supported = call.alias.is_none()
            && matches!(
                call.function,
                Function::Builtin(
                    B::ApproxCountDistinct
                        | B::Avg
                        | B::Count
                        | B::InternalCountStar
                        | B::Countif
                        | B::CovarPop
                        | B::CovarSamp
                        | B::LogicalAnd
                        | B::LogicalOr
                        | B::StddevPop
                        | B::StddevSamp
                        | B::Sum
                        | B::VarPop
                        | B::VarSamp
                )
            );
        if !is_supported {
            reject!(
                "{} is not supported in a SELECT WITH AGGREGATION_THRESHOLD query.",
                call.function.called_name(call.alias)
            );
        }
    }
    let mut options = scan.option_list.iter();
    match options.find(|option| option.name.eq_ignore_case("privacy_unit_column")) {
        Some(unit) => composite_distinct("Aggregate functions", std::slice::from_ref(&unit.value)),
        None => Ok(()),
    }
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
        Function::Builtin(builtin @ (B::BitAnd | B::BitOr | B::BitXor)) if args.len() > 1 => {
            reject!(
                "mode argument is not supported for {} function with BYTES type",
                builtin.name()
            )
        }
        _ => Ok(()),
    }
}

/// Checks what `AI.AGG` summarizes, and by which instruction.
fn ai_aggregate(function: &Function, args: &[r::Expr]) -> Result<()> {
    let (Function::Builtin(B::AiAgg), [input, instruction, ..]) = (function, args) else {
        return Ok(());
    };
    let ty = input.ty();
    if !matches!(ty, Type::String | Type::Json | Type::Struct(_)) {
        reject!(
            "The first argument to AI.AGG() must be a STRING, OBJECTREF, or STRUCT. The type \
             provided was {}.",
            ty.short_type_name()
        );
    }
    if let Some(why) = unsupported_prompt_field(ty) {
        reject!("{why}");
    }
    let is_empty = match instruction.as_literal() {
        Some(r::Value::Null) => true,
        Some(r::Value::String(text)) => text.is_empty(),
        _ => false,
    };
    if is_empty {
        reject!("AI.AGG() function requires a non-empty STRING instruction argument.");
    }
    if *instruction.ty() != Type::String {
        reject!(
            "The second argument (instruction) to AI.AGG() must be a STRING. The type provided was \
             {}.",
            instruction.ty().short_type_name()
        );
    }
    Ok(())
}

/// Checks an analytic call where BigQuery checks an aggregate call.
pub(super) fn analytic_call(call: &r::AnalyticCall) -> Result<()> {
    bitwise_mode(&call.function, &call.args)?;
    if call.distinct {
        analytic::distinct_modifier(call)?;
        composite_distinct("Analytic aggregate functions", &call.args)?;
    }
    if call.where_expr.is_some() {
        reject!("WHERE clause is not supported inside Window function call");
    }
    Ok(())
}

pub(super) fn call_and_unsupported_modifiers(call: &r::AggregateCall) -> Option<String> {
    let Function::Builtin(builtin) = call.function else {
        return Some(call.function.name().to_upper());
    };
    let name = match builtin {
        B::MaxBy | B::MinBy => "ANY_VALUE".to_owned(),
        B::AiAgg => builtin.name().to_upper(),
        _ => builtin.sql_name(),
    };
    let has_no_filter = matches!(
        builtin,
        B::ApproxTopCount
            | B::ApproxTopSum
            | B::HllCountInit
            | B::HllCountMerge
            | B::HllCountMergePartial
            | B::AiAgg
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

/// What an aggregate and a window call the type of a composite value. Those of a graph are ones.
pub(super) fn composite_name(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::GraphElement(_) | Type::GraphPath(_) => Some("STRUCT"),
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
