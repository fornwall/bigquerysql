use super::*;
use crate::bigquery::routine_language::SQL;

/// The rules of a temporary function's name and options that BigQuery applies before those that
/// hold for a stored function too.
pub(super) fn temporary_function(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(function) = stmt else {
        return Ok(());
    };
    if !function.is_temp {
        return Ok(());
    }
    if has_option(&function.option_list, "data_governance_type") {
        return reject(
            "Unknown option: data_governance_type; failed to parse CREATE [TEMP] FUNCTION \
             statement",
        );
    }
    let name = function.name_path.join(".");
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if name.starts_with(|first: char| first.is_ascii_digit()) || !name.bytes().all(is_word) {
        return reject(format!(
            "Unsupported characters in temp function name \"{name}\". Supported characters are \
             (a-z|A-Z|0-9|_)"
        ));
    }
    Ok(())
}

pub(super) fn scalar_option_value(language: &str, option: &r::ResolvedOption) -> Result<()> {
    if option.name.eq_ignore_case("data_governance_type") {
        return data_governance_type(&option.value);
    }
    if option.name.eq_ignore_case("library") {
        return library(language, &option.value);
    }
    Ok(())
}

fn library(language: &str, value: &r::Expr) -> Result<()> {
    let literal = match value {
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => return Ok(()),
        r::Expr::Literal { value, .. } => Some(value),
        _ => None,
    };
    let ty = value.ty();
    let valid_type =
        ty == &Type::String || matches!(ty, Type::Array(element) if **element == Type::String);
    if !valid_type {
        return match literal {
            Some(_) => reject(format!(
                "Expected STRING or ARRAY<STRING>; got {ty}; failed to set 'library' in function \
                 OPTIONS"
            )),
            None => Err(Error::unsupported(
                "a mistyped library option computed by an expression (BigQuery accepts it when \
                 the expression evaluates to NULL)",
            )),
        };
    }
    if language != SQL {
        return Ok(());
    }
    match literal {
        Some(r::Value::Array(libraries)) if libraries.is_empty() => Ok(()),
        Some(_) => reject("Invalid library option for language SQL"),
        None => Err(Error::unsupported(
            "a library option computed by an expression on a SQL function (BigQuery rejects it \
             unless the expression evaluates to NULL or to an empty array)",
        )),
    }
}

fn data_governance_type(value: &r::Expr) -> Result<()> {
    match value {
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => Ok(()),
        r::Expr::Literal {
            value: r::Value::String(value),
            ..
        } if !value.eq_ignore_case("DATA_MASKING") => reject(format!(
            "'{value}' is not a valid value; failed to set 'data_governance_type' in function \
             OPTIONS"
        )),
        _ => Err(Error::unsupported(
            "DATA_MASKING functions (their signature and body require a separate closed \
             validator)",
        )),
    }
}
