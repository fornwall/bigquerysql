pub(crate) const SQL: &str = "SQL";
pub(crate) const JAVASCRIPT: &str = "js";
pub(crate) const PYTHON: &str = "python";
pub(crate) const REMOTE: &str = "remote";
pub(crate) const UNDECLARED: &str = "UNDECLARED";

pub(crate) const EMPTY_DEFINITION_BODY: &str = "Empty definition body";

pub(crate) const A_TEMPORARY_FUNCTION_RUNS_JS_OR_PYTHON: &str =
    "Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION.";

pub(crate) const A_TEMPORARY_PYTHON_FUNCTION_IS_NOT_SUPPORTED: &str =
    "CREATE TEMP FUNCTION with language \"python\" is not supported";

pub(crate) fn checks_library_while_resolving(language: &str) -> bool {
    language == JAVASCRIPT || language == PYTHON
}

pub(crate) fn library_is_mistyped(ty: &crate::types::Type) -> String {
    format!(
        "Expected STRING or ARRAY<STRING>; got {ty}; {}",
        crate::product::option_setting::failed_to_set("library")
    )
}

/// Whether a procedure in `language` runs on the engine its options name: BigQuery's
/// Spark procedures take Python, Java or Scala, and it refuses every other non-SQL language.
pub(crate) fn a_procedure_language_runs_on_an_engine(language: &str) -> bool {
    ["python", "java", "scala"]
        .iter()
        .any(|engine_language| language.eq_ignore_ascii_case(engine_language))
}

pub(crate) fn procedure_does_not_support(language: &str) -> String {
    format!("CREATE PROCEDURE does not support {language}")
}

pub(crate) fn missing_engine_option(language: &str) -> String {
    format!(
        "Missing engine option for language {}",
        language.to_ascii_uppercase()
    )
}

pub(crate) fn language_is_unsupported(language: &str) -> String {
    format!("Language \"{language}\" is unsupported")
}

pub(crate) fn language_is_unsupported_for_an_aggregate(language: &str) -> String {
    format!("CREATE AGGREGATE FUNCTION with language {language} is not supported")
}
