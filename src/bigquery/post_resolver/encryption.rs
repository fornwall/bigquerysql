use super::liveness::{Reads, Site};
use super::*;
use crate::function::{BuiltinFunction, Function};
use std::borrow::Cow;

pub(super) fn checks_the_call(builtin: BuiltinFunction, args: &[r::Expr]) -> bool {
    wraps_a_keyset(builtin)
        || args
            .first()
            .is_some_and(|first| the_keyset_constructor_it_reads(builtin, first).is_some())
}

fn wraps_a_keyset(builtin: BuiltinFunction) -> bool {
    matches!(
        builtin,
        BuiltinFunction::KeysNewWrappedKeyset
            | BuiltinFunction::KeysRotateWrappedKeyset
            | BuiltinFunction::KeysRewrapKeyset
    )
}

pub(super) fn validate(
    stmt: &r::Statement,
    nodes: &Nodes<'_>,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let mut has_wrapped_key_call = false;
    for node in nodes.in_the_statement() {
        if let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        }) = node.as_expr()
        {
            has_wrapped_key_call |= wraps_a_keyset(*builtin);
            if let Some(message) = call_rejection(*builtin, args) {
                return reject(message);
            }
        }
    }
    if has_wrapped_key_call {
        settle_destination_kms_names(stmt, options)?;
    }
    Ok(())
}

struct MalformedDestination<'a> {
    name: Cow<'a, r::Value>,
    site: Site<'a>,
}

impl MalformedDestination<'_> {
    fn text(&self) -> &str {
        match &*self.name {
            r::Value::String(name) => name,
            _ => "",
        }
    }
}

fn settle_destination_kms_names(
    stmt: &r::Statement,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let mut calls = Vec::new();
    let reads = Reads::walk(stmt, |node, ancestors| {
        if let Some(r::Expr::FunctionCall {
            function: Function::Builtin(builtin),
            args,
            ..
        }) = node.as_expr()
            && wraps_a_keyset(*builtin)
        {
            calls.push((*builtin, args, Site::at(ancestors)));
        }
    });
    let liveness = reads.liveness(stmt);
    let mut malformed = Vec::new();
    for (builtin, args, site) in calls {
        if liveness.surely_ignores(&site) {
            continue;
        }
        if let Some(name) = wrapped_key_arguments(builtin, args, options)? {
            malformed.push(MalformedDestination { name, site });
        }
    }
    let Some(first) = malformed.first() else {
        return Ok(());
    };
    let live = |malformed: &MalformedDestination<'_>| liveness.surely_reads(&malformed.site);
    let one_name = malformed
        .iter()
        .all(|malformed| malformed.text() == first.text());
    if one_name && malformed.iter().any(live) {
        return reject_destination(first.text());
    }
    if !malformed.iter().all(live) {
        return Err(Error::unsupported(
            "the KMS resource name format check of a KEYS.REWRAP_KEYSET call in a WITH query or computed column the statement may never read",
        ));
    }
    reject_destination(first.text())
}

fn reject_destination(name: &str) -> Result<()> {
    reject(format!(
        "KMS Key should be in the following format: gcp-kms://projects/{{project_id}}/locations/{{location}}/keyRings/{{key_ring_name}}/cryptoKeys/{{key_name}}\nProvided: {name}"
    ))
}

fn the_keyset_constructor_it_reads(
    builtin: BuiltinFunction,
    first: &r::Expr,
) -> Option<(BuiltinFunction, &'static str)> {
    match builtin {
        BuiltinFunction::DlpDeterministicEncrypt | BuiltinFunction::DlpDeterministicDecrypt => {
            Some((
                BuiltinFunction::DlpKeyChain,
                "The STRUCT input to dlp encryption functions must be the direct output of DLP_KEY_CHAIN function without transformations.",
            ))
        }
        BuiltinFunction::AeadEncrypt
        | BuiltinFunction::AeadDecryptBytes
        | BuiltinFunction::AeadDecryptString
        | BuiltinFunction::DeterministicEncrypt
        | BuiltinFunction::DeterministicDecryptBytes
        | BuiltinFunction::DeterministicDecryptString
            if matches!(first.ty(), Type::Struct(_)) =>
        {
            Some((
                BuiltinFunction::KeysKeysetChain,
                "The STRUCT input to encryption functions must be the direct output of KEYS.KEYSET_CHAIN function without transformations.",
            ))
        }
        _ => None,
    }
}

fn call_rejection(builtin: BuiltinFunction, args: &[r::Expr]) -> Option<&'static str> {
    let first = args.first()?;
    let (constructor, message) = the_keyset_constructor_it_reads(builtin, first)?;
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

fn wrapped_key_arguments<'a>(
    builtin: BuiltinFunction,
    args: &'a [r::Expr],
    options: &'a crate::AnalyzeOptions,
) -> Result<Option<Cow<'a, r::Value>>> {
    let checked = match builtin {
        BuiltinFunction::KeysNewWrappedKeyset => 1,
        BuiltinFunction::KeysRotateWrappedKeyset => 2,
        BuiltinFunction::KeysRewrapKeyset => 3,
        _ => return Ok(None),
    };
    let mut destination = None;
    for (index, argument) in args.iter().take(checked).enumerate() {
        let problem = if !crate::analyzer::is_constant_expression(argument) {
            Some("a constant")
        } else {
            let Some(value) = crate::analyzer::folded_constant_with_parameters(argument, options)
            else {
                return Err(Error::unsupported(format!(
                    "Constant folding for argument at index {index} to {}",
                    builtin.name()
                )));
            };
            if matches!(*value, r::Value::Null) {
                Some("non null")
            } else {
                if builtin == BuiltinFunction::KeysRewrapKeyset && index == 1 {
                    destination = Some(value);
                }
                None
            }
        };
        if let Some(problem) = problem {
            return reject(format!(
                "{} requires argument at index {index} to be {problem}",
                builtin.name()
            ));
        }
    }
    Ok(destination
        .filter(|value| matches!(&**value, r::Value::String(name) if !is_kms_crypto_key_uri(name))))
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
