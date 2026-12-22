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
    Err(invalid!(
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
            Err(invalid!("Unsupported {} function.", builtin.sql_name()))
        }
        B::ArrayIncludes | B::ArrayIncludesAll | B::ArrayIncludesAny => Err(invalid!(
            "Function {} is not yet implemented.",
            builtin.name().to_upper()
        )),
        B::ObjGetAccessUrl if !matches!(args[1].as_literal(), Some(r::Value::String(_))) => {
            Err(invalid!(
                "Unexpected 2nd argument for obj.get_access_url. It must be a string literal \
                 specifying the mode 'RW' or 'R'."
            ))
        }
        B::ArrayIsDistinct => match args.first().map(r::Expr::ty) {
            Some(array @ Type::Array(element)) => match element.as_ref() {
                Type::Range(_) => Err(invalid!(
                    "Array of element type {} is not supported by ARRAY_IS_DISTINCT",
                    element.external_name()
                )),
                Type::Float64 | Type::Struct(_) | Type::Interval => Err(invalid!(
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

/// Refuses the first call that has an error whose result the query reads. `first` is the error of
/// the first in `stmt` or in a function body it calls.
pub(super) fn first_read_call(
    stmt: &r::Statement,
    first: &str,
    error_of: fn(&r::Expr) -> Option<String>,
) -> Result<()> {
    let mut errors = Vec::new();
    let liveness = Liveness::of(stmt, |node, ancestors| {
        let error = node.as_expr().and_then(error_of);
        errors.extend(error.map(|error| (Location::of(ancestors), error)));
    });
    if errors.is_empty() {
        reject!("{first}");
    }
    let read = (errors.into_iter()).find(|(location, _)| liveness.surely_reads(location));
    reject_if(read.map(|(_, error)| error))
}

/// An aggregate call to a function BigQuery supports only as a scalar or analytic function, or
/// only without DISTINCT.
pub(super) fn unsupported_aggregate_form(expr: &r::Expr) -> Option<String> {
    let r::Expr::AggregateFunctionCall(call) = expr else {
        return None;
    };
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

/// Why BigQuery refuses the value of an argument when it plans the call of an AI function.
pub(super) fn refused_ai_argument(expr: &r::Expr) -> Option<String> {
    use BuiltinFunction as B;
    let r::Expr::FunctionCall {
        function: Function::Builtin(function @ (B::AiIf | B::AiScore | B::AiClassify)),
        signature,
        args,
        ..
    } = expr
    else {
        return None;
    };
    let parameters = signature.arguments(args);
    let passed = parameters.iter().filter(|it| it.occurrences > 0).zip(args);
    let literal = |name| {
        let mut passed = passed.clone();
        passed.find_map(|(parameter, arg)| {
            arg.as_literal().filter(|_| parameter.name() == Some(name))
        })
    };
    if let Some(r::Value::Float64(ratio)) = literal("max_error_ratio")
        && !(0.0..=1.0).contains(ratio)
    {
        return Some(format!(
            "The max_error_ratio argument to {} must be between 0.0 and 1.0.",
            function.name()
        ));
    }
    let Some(r::Value::Array(categories)) = literal("categories") else {
        return None;
    };
    if !(2..=100).contains(&categories.len()) {
        return Some(
            "categories must be an array containing at least 2 and at most 100 elements.".into(),
        );
    }
    let has_null = categories.contains(&r::Value::Null);
    has_null.then(|| "The category list contains a null element.".to_owned())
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
