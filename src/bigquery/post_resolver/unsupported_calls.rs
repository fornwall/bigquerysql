use super::liveness::{Liveness, Location};
use super::*;
use crate::ascii::AsciiCase as _;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::Node;

/// The `SAFE.` prefix of a call, which BigQuery checks before reading the arguments.
pub(super) fn safe_prefix(expr: &r::Expr) -> Result<()> {
    let r::Expr::FunctionCall {
        function,
        alias,
        args,
        error_mode: r::ErrorMode::SafeErrorMode,
        ..
    } = expr
    else {
        return Ok(());
    };
    if let Function::Builtin(builtin) = function
        && builtin.supports_safe_prefix()
        && !args
            .first()
            .is_some_and(|first| overload_does_not_support_safe(*builtin, first.ty()))
    {
        return Ok(());
    }
    reject(format!(
        "SAFE with function {} is not supported.",
        function.called_name(*alias)
    ))
}

/// The calls of BigQuery's own table functions that it refuses when it plans the statement.
pub(super) fn planned_builtin_table_functions(
    stmt: &r::Statement,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    nodes_through_called_bodies(stmt).try_for_each(|(node, _)| match node {
        Node::Scan(r::Scan::Tvf(tvf)) => crate::analyzer::check_planned_builtin_tvf(tvf, options),
        _ => Ok(()),
    })
}

/// The builtin calls BigQuery does not support, which it checks once it has read the arguments.
pub(super) fn unsupported_call(expr: &r::Expr) -> Result<()> {
    use BuiltinFunction as B;
    let r::Expr::FunctionCall {
        function: Function::Builtin(builtin),
        args,
        error_mode,
        ..
    } = expr
    else {
        return Ok(());
    };
    match builtin {
        B::AeadEnvelopeEncrypt | B::AeadEnvelopeDecryptString | B::AeadEnvelopeDecryptBytes
            if *error_mode == r::ErrorMode::DefaultErrorMode =>
        {
            reject(format!("Unsupported {} function.", builtin.sql_name()))
        }
        B::ArrayIncludes | B::ArrayIncludesAll | B::ArrayIncludesAny => reject(format!(
            "Function {} is not yet implemented.",
            builtin.name().to_upper()
        )),
        B::ArrayIsDistinct => match args.first().map(r::Expr::ty) {
            Some(array @ Type::Array(element)) => match element.as_ref() {
                Type::Range(_) => reject(format!(
                    "Array of element type {} is not supported by ARRAY_IS_DISTINCT",
                    element.external_name()
                )),
                Type::Float64 | Type::Struct(_) | Type::Interval => reject(format!(
                    "Type {} is not supported by ARRAY_IS_DISTINCT function.",
                    array.debug_string()
                )),
                _ => Ok(()),
            },
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// The first aggregate call of a form BigQuery does not support whose result the query reads.
/// `first` is the error of the first in `stmt` or in a function body it calls.
pub(super) fn unsupported_aggregate(stmt: &r::Statement, first: &str) -> Result<()> {
    let mut errors = Vec::new();
    let liveness = Liveness::of(stmt, |node, ancestors| {
        if let Node::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && let Some(error) = unsupported_aggregate_form(call)
        {
            errors.push((Location::of(ancestors), error));
        }
    });
    if errors.is_empty() {
        return reject(first);
    }
    let read = (errors.into_iter()).find(|(location, _)| liveness.surely_reads(location));
    reject_if(read.map(|(_, error)| error))
}

/// An aggregate call to a function BigQuery supports only as a scalar or analytic function, or
/// only without DISTINCT.
pub(super) fn unsupported_aggregate_form(call: &r::AggregateCall) -> Option<String> {
    match call.function {
        Function::Builtin(BuiltinFunction::ApproxTopSum) if call.distinct => Some(format!(
            "DISTINCT aggregator 'approx_top_sum' with {} arguments is not supported.",
            call.args.len()
        )),
        Function::Builtin(
            builtin @ (BuiltinFunction::ElementwiseAvg
            | BuiltinFunction::ElementwiseSum
            | BuiltinFunction::PercentileCont
            | BuiltinFunction::PercentileDisc
            | BuiltinFunction::StNearestNeighbors),
        ) => Some(format!(
            "{} aggregate function is not supported.",
            builtin.name()
        )),
        _ => None,
    }
}

/// Whether BigQuery does not support `SAFE.` on the overload of `builtin` with this first
/// argument type, though it supports it on another one. An untyped `NULL` selects the `STRING`
/// overload of a JSON function (dry runs 2026-08-13 and 2026-08-19).
fn overload_does_not_support_safe(builtin: BuiltinFunction, first_argument: &Type) -> bool {
    use BuiltinFunction as B;
    match builtin {
        B::Ascii => *first_argument == Type::Bytes,
        B::Date => matches!(first_argument, Type::Date | Type::String),
        B::Datetime => matches!(first_argument, Type::Datetime | Type::String),
        B::Time => *first_argument == Type::Time,
        B::Timestamp => *first_argument == Type::Timestamp,
        B::AeadEncrypt
        | B::AeadDecryptBytes
        | B::DeterministicEncrypt
        | B::DeterministicDecryptBytes => matches!(first_argument, Type::Struct(_)),
        B::JsonExtract
        | B::JsonExtractArray
        | B::JsonExtractScalar
        | B::JsonExtractStringArray
        | B::JsonQuery
        | B::JsonQueryArray
        | B::JsonValue
        | B::JsonValueArray => *first_argument == Type::String,
        B::String => matches!(first_argument, Type::Date | Type::Time | Type::Datetime),
        _ => false,
    }
}
