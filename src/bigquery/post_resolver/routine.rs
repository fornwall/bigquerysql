//! The rules of `CREATE FUNCTION` and `CREATE TABLE FUNCTION`.

use super::*;
use crate::ascii::NameSet;
use crate::bigquery::routine_language::{
    JAVASCRIPT, PYTHON, REMOTE, SQL, unsupported_aggregate_language, unsupported_language,
};
use crate::catalog::{Column, TableValuedFunctionArgumentKind, TableValuedFunctionResult};

/// What BigQuery rejects before it reads the stored bodies that the function uses.
pub(super) fn unsupported_function(function: &r::CreateFunctionStmt) -> Result<()> {
    if function.is_temp {
        return temporary_function(function);
    }
    if function.is_aggregate {
        return Ok(());
    }
    if function.language == PYTHON {
        return Err(Error::unsupported(
            "a python function (its entry_point and runtime_version options are not modelled)",
        ));
    }
    if function.language.eq_ignore_case(REMOTE) {
        return Err(Error::unsupported(
            "LANGUAGE remote on CREATE FUNCTION (BigQuery reads it as a REMOTE function)",
        ));
    }
    Ok(())
}

fn temporary_function(function: &r::CreateFunctionStmt) -> Result<()> {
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

/// The language of a temporary or aggregate function, which BigQuery checks before its options.
pub(super) fn temporary_or_aggregate_language(function: &r::CreateFunctionStmt) -> Result<()> {
    let language = function.language.as_str();
    if language == SQL || language == JAVASCRIPT {
        return Ok(());
    }
    if !function.is_temp {
        let error = || unsupported_aggregate_language(language);
        return reject_if(function.is_aggregate.then(error));
    }
    if language.eq_ignore_case(REMOTE) {
        return Ok(());
    }
    let message = if language != PYTHON {
        "Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION."
            .to_string()
    } else if function.is_aggregate {
        unsupported_aggregate_language(PYTHON)
    } else {
        "CREATE TEMP FUNCTION with language \"python\" is not supported".to_string()
    };
    Err(Error::script_step_restriction(None, message))
}

pub(super) fn stored_scalar_language(function: &r::CreateFunctionStmt) -> Result<()> {
    let language = function.language.as_str();
    if function.is_temp || function.is_aggregate || [SQL, JAVASCRIPT, PYTHON].contains(&language) {
        return Ok(());
    }
    reject(unsupported_language(language))
}

/// A stored SQL function takes no determinism specifier, and a stored JavaScript function only
/// `DETERMINISTIC` or `NOT DETERMINISTIC`; a temporary function takes any of them.
pub(super) fn stored_function_determinism(function: &r::CreateFunctionStmt) -> Result<()> {
    use ast::DeterminismLevel as D;
    match function.determinism_level {
        _ if function.is_temp => Ok(()),
        D::Unspecified => Ok(()),
        _ if function.language == SQL => {
            reject("determinism specifier is not available for SQL UDFs")
        }
        D::Immutable | D::Stable | D::Volatile if function.language == JAVASCRIPT => {
            reject("Only DETERMINISTIC/NOT DETERMINISTIC are supported determinism specifiers.")
        }
        D::Deterministic | D::NotDeterministic | D::Immutable | D::Stable | D::Volatile => Ok(()),
    }
}

pub(super) fn templated_aggregate_argument(function: &r::CreateFunctionStmt) -> Result<()> {
    let mut arguments = function.signature.arguments.iter();
    if !function.is_aggregate
        || !arguments.any(|argument| matches!(argument.ty, r::SignatureType::AnyType))
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        None,
        if function.is_temp {
            "User defined aggregate function does not support template argument"
        } else {
            "ANY TYPE arguments are not supported for aggregate functions"
        },
    ))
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

/// The language of a stored table function, then a column that its query returns twice.
pub(super) fn table_function_query(function: &r::CreateTableFunctionStmt) -> Result<()> {
    if function.is_temp {
        return Ok(());
    }
    if function.language != SQL {
        return reject(unsupported_language(&function.language));
    }
    if let TableValuedFunctionResult::RelationWithSchema(columns) = &function.signature.result
        && function.query.is_some()
    {
        let mut seen = NameSet::default();
        let repeated = columns.iter().find(|column| !seen.insert(column.name()));
        reject_if(repeated.map(|column| {
            let name = column.name();
            format!("Table valued function has a duplicate column: {name}")
        }))?;
    }
    Ok(())
}

/// A `TABLE<...>` that the signature declares needs a name for each of its columns, and distinct
/// ones when compared with case.
pub(super) fn declared_table_columns(function: &r::CreateTableFunctionStmt) -> Result<()> {
    if function.is_temp {
        return Ok(());
    }
    for argument in &function.signature.arguments {
        if let TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } = &argument.kind
        {
            unnamed_or_repeated_column(columns)?;
        }
    }
    match &function.signature.result {
        TableValuedFunctionResult::RelationWithSchema(columns)
            if function.has_explicit_return_schema =>
        {
            unnamed_or_repeated_column(columns)
        }
        _ => Ok(()),
    }
}

fn unnamed_or_repeated_column(columns: &[Column]) -> Result<()> {
    let mut seen = crate::hash::FastSet::default();
    match columns
        .iter()
        .find(|column| column.name().is_empty() || !seen.insert(column.name()))
    {
        None => Ok(()),
        Some(column) if column.name().is_empty() => reject("TABLE column name cannot be empty"),
        Some(column) => reject(format!(
            "TABLE has multiple columns named \"{}\"",
            column.name()
        )),
    }
}
