use super::*;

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
        && builtin.is_inlined()
    {
        reject!(
            "SAFE mode calls to {} are not supported.",
            builtin.sql_name()
        );
    }
    if let Function::Builtin(builtin) = function
        && builtin.supports_safe_prefix()
        && !overload_does_not_support_safe(*builtin, args)
    {
        return Ok(());
    }
    reject!(
        "SAFE with function {} is not supported.",
        function.called_name(*alias)
    )
}

/// The calls of BigQuery's own table functions that it refuses when it plans the statement.
pub(super) fn planned_builtin_table_functions(
    stmt: &r::Statement,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    nodes_through_called_bodies(Node::Statement(stmt)).try_for_each(|(node, _)| match node {
        Node::Scan(r::Scan::Tvf(tvf)) => crate::analyzer::check_planned_builtin_tvf(tvf, options),
        _ => Ok(()),
    })
}

/// `SECURE_CONTEXT`, which reads a value of the request, in `stmt`.
pub(super) fn secure_context(stmt: &r::Statement) -> Result<()> {
    let is_call = |expr: &r::Expr| matches!(expr.as_builtin_call(), Some((B::SecureContext, _)));
    if !nodes_except_options(Node::Statement(stmt)).any(|node| node.as_expr().is_some_and(is_call))
    {
        return Ok(());
    }
    match stmt {
        r::Statement::CreateView(_) => Ok(()),
        r::Statement::CreateRowAccessPolicy(_) => reject!("SECURE_CONTEXT() is not supported."),
        _ => reject!(
            "SECURE_CONTEXT() is only supported inside logical view definitions or row access \
             policy definitions."
        ),
    }
}

/// The builtin calls BigQuery does not support, which it checks once it has read the arguments.
pub(super) fn unsupported_call(builtin: BuiltinFunction, args: &[r::Expr]) -> Result<()> {
    match builtin {
        B::AeadEnvelopeEncrypt | B::AeadEnvelopeDecryptString | B::AeadEnvelopeDecryptBytes => {
            reject!("Unsupported {} function.", builtin.sql_name())
        }
        B::ArrayIncludes | B::ArrayIncludesAll | B::ArrayIncludesAny => reject!(
            "Function {} is not yet implemented.",
            builtin.name().to_upper()
        ),
        B::ObjGetAccessUrl if !matches!(args[1].as_literal(), Some(r::Value::String(_))) => {
            reject!(
                "Unexpected 2nd argument for obj.get_access_url. It must be a string literal \
                 specifying the mode 'RW' or 'R'."
            )
        }
        B::ArrayIsDistinct => match args.first().map(r::Expr::ty) {
            Some(array @ Type::Array(element)) => match element.as_ref() {
                Type::Range(_) => reject!(
                    "Array of element type {} is not supported by ARRAY_IS_DISTINCT",
                    element.external_name()
                ),
                Type::Float64 | Type::Struct(_) | Type::Interval => reject!(
                    "Type {} is not supported by ARRAY_IS_DISTINCT function.",
                    array.debug_string()
                ),
                _ => Ok(()),
            },
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// Whether BigQuery does not support `SAFE.` on the overload of `builtin` for `args`, though it
/// supports it on another one. An untyped `NULL` selects the `STRING` overload of a JSON function
/// (dry runs 2026-08-13 and 2026-08-19).
fn overload_does_not_support_safe(builtin: BuiltinFunction, args: &[r::Expr]) -> bool {
    let Some(first_argument) = args.first().map(r::Expr::ty) else {
        return false;
    };
    match builtin {
        B::KeysKeysetChain => args.len() == 3,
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
