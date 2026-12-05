use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;

pub(super) const RAW_KEY_TYPES: [&str; 2] = ["AES_CBC_PKCS", "AES_GCM"];

pub(super) const KEYSET_KEY_TYPES: [&str; 2] =
    ["AEAD_AES_GCM_256", "DETERMINISTIC_AEAD_AES_SIV_CMAC_256"];

pub(super) fn check_key_type(
    builtin: BuiltinFunction,
    args: &[r::Expr],
    span: Span,
    position: usize,
    supported: [&str; 2],
) -> Result<()> {
    let Some(argument) = args.get(position) else {
        return Ok(());
    };
    let prefix = || {
        let ordinal = if position == 0 { "First" } else { "Second" };
        format!(
            "{ordinal} argument (key type) in function {}",
            builtin.sql_name()
        )
    };
    let value = match argument {
        r::Expr::Parameter { .. } => return Ok(()),
        r::Expr::Literal {
            value: r::Value::String(value),
            has_explicit_type: false,
            ..
        } => value,
        r::Expr::Literal {
            value,
            has_explicit_type: false,
            ..
        } if !matches!(value, r::Value::Null) => return Ok(()),
        _ => {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!("{} must be a string literal or query parameter", prefix()),
            ));
        }
    };
    if supported.contains(&value.as_str()) {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "{} must be one of '{}', '{}', but is '{value}'",
            prefix(),
            supported[0],
            supported[1]
        ),
    ))
}
