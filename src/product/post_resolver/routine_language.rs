use super::*;
use crate::product::routine_language::{
    A_TEMPORARY_FUNCTION_RUNS_JS_OR_PYTHON, A_TEMPORARY_PYTHON_FUNCTION_IS_NOT_SUPPORTED,
    JAVASCRIPT, PYTHON, REMOTE, SQL, UNDECLARED, language_is_unsupported,
    language_is_unsupported_for_an_aggregate,
};

pub(super) fn a_temporary_function_language(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateFunction(function) = stmt else {
        return Ok(());
    };
    if function.create_scope != r::CreateScope::CreateTemp {
        return Ok(());
    }
    let language = function.language.as_str();
    if language == SQL || language == JAVASCRIPT || language.eq_ignore_ascii_case(REMOTE) {
        return Ok(());
    }
    let refusal = if language != PYTHON {
        A_TEMPORARY_FUNCTION_RUNS_JS_OR_PYTHON.to_string()
    } else if function.is_aggregate {
        language_is_unsupported_for_an_aggregate(PYTHON)
    } else {
        A_TEMPORARY_PYTHON_FUNCTION_IS_NOT_SUPPORTED.to_string()
    };
    Err(Error::script_step_restriction(None, refusal))
}

pub(super) fn a_language_not_modelled(stmt: &r::Statement) -> Result<()> {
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
    if function.language.eq_ignore_ascii_case(REMOTE) {
        return Err(Error::unsupported(
            "LANGUAGE remote on CREATE FUNCTION (BigQuery reads it as a REMOTE function)",
        ));
    }
    Ok(())
}

pub(super) fn a_language_refused_before_option_values(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && function.is_aggregate
                && function.language != SQL
                && function.language != JAVASCRIPT =>
        {
            refuse(language_is_unsupported_for_an_aggregate(&function.language))
        }
        r::Statement::CreateTableFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && function.language != SQL
                && function.language != UNDECLARED =>
        {
            refuse(language_is_unsupported(&function.language))
        }
        _ => Ok(()),
    }
}

pub(super) fn a_language_refused_after_option_values(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateFunction(function)
            if function.create_scope != r::CreateScope::CreateTemp
                && !function.is_aggregate
                && ![SQL, JAVASCRIPT, PYTHON].contains(&function.language.as_str()) =>
        {
            refuse(language_is_unsupported(&function.language))
        }
        _ => Ok(()),
    }
}
