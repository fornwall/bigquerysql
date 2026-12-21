use super::*;
use crate::bigquery::routine_language::{
    self, JAVASCRIPT, PYTHON, REMOTE, SQL, UNDECLARED, unsupported_aggregate_language,
};

pub(super) fn temporary_function_language(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(function) = stmt else {
        return Ok(());
    };
    if function.create_scope != r::CreateScope::CreateTemp {
        return Ok(());
    }
    let language = function.language.as_str();
    if language == SQL || language == JAVASCRIPT || language.eq_ignore_case(REMOTE) {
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

pub(super) fn unsupported_language(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(function) = stmt else {
        return Ok(());
    };
    if function.create_scope == r::CreateScope::CreateTemp || function.is_aggregate {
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

pub(super) fn aggregate_or_table_function_language(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && function.is_aggregate
                && function.language != SQL
                && function.language != JAVASCRIPT =>
        {
            reject(unsupported_aggregate_language(&function.language))
        }
        r::Statement::CreateTableFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && function.language != SQL
                && function.language != UNDECLARED =>
        {
            reject(routine_language::unsupported_language(&function.language))
        }
        _ => Ok(()),
    }
}

/// A stored SQL function takes no determinism specifier, and a stored JavaScript function only
/// `DETERMINISTIC` or `NOT DETERMINISTIC`; a temporary function takes any of them.
pub(super) fn stored_function_determinism(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(function) = stmt else {
        return Ok(());
    };
    if function.create_scope == r::CreateScope::CreateTemp {
        return Ok(());
    }
    match function.determinism_level {
        r::DeterminismLevel::Unspecified => Ok(()),
        _ if function.language == SQL => {
            reject("determinism specifier is not available for SQL UDFs")
        }
        r::DeterminismLevel::Immutable
        | r::DeterminismLevel::Stable
        | r::DeterminismLevel::Volatile
            if function.language == JAVASCRIPT =>
        {
            reject("Only DETERMINISTIC/NOT DETERMINISTIC are supported determinism specifiers.")
        }
        r::DeterminismLevel::Deterministic
        | r::DeterminismLevel::NotDeterministic
        | r::DeterminismLevel::Immutable
        | r::DeterminismLevel::Stable
        | r::DeterminismLevel::Volatile => Ok(()),
    }
}

pub(super) fn scalar_function_language(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && !function.is_aggregate
                && ![SQL, JAVASCRIPT, PYTHON].contains(&function.language.as_str()) =>
        {
            reject(routine_language::unsupported_language(&function.language))
        }
        _ => Ok(()),
    }
}
