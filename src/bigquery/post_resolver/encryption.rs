use super::liveness::{Liveness, Location};
use super::*;
use crate::analyzer::FPE_KEY_TYPE;
use crate::catalog::{ConstantEvaluation, ConstantEvaluator};
use crate::function::{BuiltinFunction, Function};

pub(super) fn has_checked_arguments(builtin: BuiltinFunction, args: &[r::Expr]) -> bool {
    is_wrapped_keyset_function(builtin)
        || args
            .first()
            .is_some_and(|first| required_keyset_constructor(builtin, first).is_some())
}

fn is_wrapped_keyset_function(builtin: BuiltinFunction) -> bool {
    matches!(
        builtin,
        BuiltinFunction::KeysNewWrappedKeyset
            | BuiltinFunction::KeysRotateWrappedKeyset
            | BuiltinFunction::KeysRewrapKeyset
    )
}

pub(super) fn validate(stmt: &r::Statement, context: &Context<'_>) -> Result<()> {
    let mut has_wrapped_key_call = false;
    for node in nodes_except_options(r::visit::Node::Statement(stmt)) {
        if let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        }) = node.as_expr()
        {
            has_wrapped_key_call |= is_wrapped_keyset_function(*builtin);
            if let Some(message) = keyset_argument_error(*builtin, args) {
                reject!("{message}");
            }
        }
    }
    if has_wrapped_key_call {
        check_destination_kms_names(stmt, context)?;
    }
    Ok(())
}

fn check_destination_kms_names(stmt: &r::Statement, context: &Context<'_>) -> Result<()> {
    let mut calls = Vec::new();
    let liveness = Liveness::of(stmt, |node, ancestors| {
        if let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        }) = node.as_expr()
            && is_wrapped_keyset_function(*builtin)
        {
            calls.push((*builtin, args, Location::of(ancestors)));
        }
    });
    let mut malformed = Vec::new();
    for (builtin, args, location) in calls {
        if !liveness.surely_ignores(&location)
            && let Some(name) = malformed_destination(builtin, args, context)?
        {
            malformed.push((name, liveness.surely_reads(&location)));
        }
    }
    let Some((name, _)) = malformed.first() else {
        return Ok(());
    };
    let same_name = malformed.iter().all(|(other, _)| other == name);
    let mut is_read = malformed.iter().map(|(_, is_read)| *is_read);
    if (same_name && is_read.clone().any(|is_read| is_read)) || is_read.all(|is_read| is_read) {
        reject!(
            "KMS Key should be in the following format: \
             gcp-kms://projects/{{project_id}}/locations/{{location}}/keyRings/{{key_ring_name}}/\
             cryptoKeys/{{key_name}}\nProvided: {name}"
        );
    }
    Err(Error::unsupported(
        "the KMS resource name format check of a KEYS.REWRAP_KEYSET call in a WITH query or \
         computed column the statement may never read",
    ))
}

fn required_keyset_constructor(
    builtin: BuiltinFunction,
    first: &r::Expr,
) -> Option<(BuiltinFunction, &'static str)> {
    match builtin {
        BuiltinFunction::DlpDeterministicEncrypt | BuiltinFunction::DlpDeterministicDecrypt => {
            Some((
                BuiltinFunction::DlpKeyChain,
                "The STRUCT input to dlp encryption functions must be the direct output of \
                 DLP_KEY_CHAIN function without transformations.",
            ))
        }
        BuiltinFunction::AeadEncrypt
        | BuiltinFunction::AeadDecryptBytes
        | BuiltinFunction::AeadDecryptString
        | BuiltinFunction::DeterministicEncrypt
        | BuiltinFunction::DeterministicDecryptBytes
        | BuiltinFunction::DeterministicDecryptString
        | BuiltinFunction::FpeEncrypt
        | BuiltinFunction::FpeDecrypt
            if matches!(first.ty(), Type::Struct(_)) =>
        {
            Some((
                BuiltinFunction::KeysKeysetChain,
                "The STRUCT input to encryption functions must be the direct output of \
                 KEYS.KEYSET_CHAIN function without transformations.",
            ))
        }
        _ => None,
    }
}

fn keyset_argument_error(builtin: BuiltinFunction, args: &[r::Expr]) -> Option<&'static str> {
    let first = args.first()?;
    let (constructor, message) = required_keyset_constructor(builtin, first)?;
    let r::Expr::FunctionCall {
        function: Function::Builtin(first_builtin),
        args: first_args,
        ..
    } = first
    else {
        return Some(message);
    };
    if *first_builtin != constructor {
        return Some(message);
    }
    if constructor == BuiltinFunction::KeysKeysetChain && first_args.len() != 2 {
        return Some(
            "KEYS.KEYSET_CHAIN as an argument to an encryption function must have 2 arguments.",
        );
    }
    None
}

/// Checks the key arguments of a call that wraps a keyset, and returns the name of the key that
/// KEYS.REWRAP_KEYSET encrypts it with if that name is malformed.
fn malformed_destination(
    builtin: BuiltinFunction,
    args: &[r::Expr],
    context: &Context<'_>,
) -> Result<Option<String>> {
    let checked = match builtin {
        BuiltinFunction::KeysNewWrappedKeyset => args.len(),
        BuiltinFunction::KeysRotateWrappedKeyset => 2,
        BuiltinFunction::KeysRewrapKeyset => 3,
        _ => return Ok(None),
    };
    let mut destination = None;
    for (index, argument) in args.iter().take(checked).enumerate() {
        let required = |what| {
            Err(invalid!(
                "{} requires argument at index {index} to be {what}",
                builtin.name()
            ))
        };
        if !crate::analyzer::is_constant_expression(argument) {
            return required("a constant");
        }
        let value = match crate::analyzer::known_value(argument, context.options) {
            Some(value) => value.clone(),
            None => match crate::catalog::evaluated_constant(
                context.catalog,
                argument,
                ConstantEvaluator::Statement,
            )? {
                ConstantEvaluation::Evaluated(value) => value,
                ConstantEvaluation::EvaluationError(_) => return required("a constant"),
                ConstantEvaluation::NotEvaluated => {
                    return Err(Error::unsupported(format!(
                        "Constant folding for argument at index {index} to {}",
                        builtin.name()
                    )));
                }
            },
        };
        match value {
            r::Value::Null => return required("non null"),
            r::Value::String(name)
                if builtin == BuiltinFunction::KeysRewrapKeyset
                    && index == 1
                    && !is_kms_crypto_key_uri(&name) =>
            {
                destination = Some(name);
            }
            _ => {}
        }
    }
    if builtin == BuiltinFunction::KeysNewWrappedKeyset {
        if args.len() > 2 {
            // BigQuery builds the key to check its metadata, and limits the size of the key.
            return Err(Error::unsupported(
                "the metadata of a key that KEYS.NEW_WRAPPED_KEYSET wraps",
            ));
        }
        if matches!(args[1].as_literal(), Some(r::Value::String(ty)) if ty == FPE_KEY_TYPE) {
            reject!("KEYS.NEW_KEYSET with key type FPE_FF1 requires metadata JSON");
        }
    }
    Ok(destination)
}

fn is_kms_crypto_key_uri(name: &str) -> bool {
    let Some(path) = name.strip_prefix("gcp-kms://projects/") else {
        return false;
    };
    let segments: Vec<&str> = path.split('/').collect();
    let [
        project,
        "locations",
        location,
        "keyRings",
        key_ring,
        "cryptoKeys",
        crypto_key,
    ] = segments[..]
    else {
        return false;
    };
    (1..=100).contains(&project.chars().count())
        && [location, key_ring, crypto_key]
            .into_iter()
            .all(is_kms_resource_id)
}

fn is_kms_resource_id(id: &str) -> bool {
    (1..=63).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}
