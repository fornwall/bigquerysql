use super::*;
use crate::ascii::AsciiCase as _;
use crate::function::{BuiltinFunction, Function};

/// The `SAFE.` prefix of a builtin call, which BigQuery checks before reading the arguments.
pub(super) fn safe_prefix(expr: &r::Expr) -> Result<()> {
    let r::Expr::FunctionCall {
        function: function @ Function::Builtin(builtin),
        alias,
        args,
        error_mode: r::ErrorMode::SafeErrorMode,
        ..
    } = expr
    else {
        return Ok(());
    };
    if builtin.supports_safe_prefix()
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

pub(super) fn nearest_neighbor_argument(call: &r::AnalyticCall) -> Option<Error> {
    if call.function != Function::Builtin(BuiltinFunction::StNearestNeighbors) {
        return None;
    }
    let (index, arg) = call
        .args
        .iter()
        .enumerate()
        .skip(2)
        .find(|(_, arg)| !crate::analyzer::is_constant_expression(arg))?;
    if r::visit::Node::Expr(arg).descendants().any(|node| {
        matches!(
            node.as_expr(),
            Some(r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_))
        )
    }) {
        return Some(Error::unsupported(
            "an ST_NEAREST_NEIGHBORS analytic argument computed by a subquery or WITH expression",
        ));
    }
    Some(Error::product_restriction(
        None,
        format!(
            "Argument {} to analytic function 'st_nearest_neighbors' has to be a constant.",
            index + 1
        ),
    ))
}

/// An aggregate call to a function BigQuery supports only as a scalar or analytic function.
pub(super) fn unsupported_aggregate_form(call: &r::AggregateCall) -> Option<String> {
    match call.function {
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
