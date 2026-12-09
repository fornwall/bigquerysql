use crate::ascii::EqIgnoreCase as _;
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
/// Spark procedures take Python, Java or Scala, and it rejects every other non-SQL language.
pub(crate) fn a_procedure_language_runs_on_an_engine(language: &str) -> bool {
    ["python", "java", "scala"]
        .iter()
        .any(|engine_language| language.eq_ignore_case(engine_language))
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

/// Whether a procedure's `engine` option names Spark, the only engine BigQuery offers, in any
/// case.
pub(crate) fn names_the_spark_engine(engine: &str) -> bool {
    engine.eq_ignore_case("SPARK")
}

/// Whether BigQuery rejects setting procedure option `option`, named in any case, to `NULL`.
pub(crate) fn a_procedure_option_is_not_nullable(option: &str) -> bool {
    ["strict_mode", "runtime_version"]
        .iter()
        .any(|name| option.eq_ignore_case(name))
}

pub(crate) fn null_is_not_allowed_for_a_procedure_option(written: &str) -> String {
    format!(
        "NULL is not allowed for {}; failed to set '{written}' in procedure OPTIONS",
        crate::ascii::lower(written).as_str()
    )
}

/// The Spark options a SQL procedure may not set, in the order BigQuery rejects them whatever
/// order they are written in.
const SPARK_OPTIONS_IN_REJECTION_ORDER: [&str; 10] = [
    "runtime_version",
    "container_image",
    "properties",
    "main_file_uri",
    "py_file_uris",
    "jar_uris",
    "file_uris",
    "archive_uris",
    "engine",
    "main_class",
];

/// BigQuery's rejection of the first Spark option a SQL procedure sets to a value other than
/// `NULL`, as `is_set` reports for each option name.
pub(crate) fn a_sql_procedure_sets_a_spark_option(is_set: impl Fn(&str) -> bool) -> Option<String> {
    SPARK_OPTIONS_IN_REJECTION_ORDER
        .into_iter()
        .find(|option| is_set(option))
        .map(|option| format!("Invalid {option} option for language SQL"))
}

/// How BigQuery rejects a Spark procedure without a connection once its options are set.
pub(crate) enum SparkProcedureWithoutAConnection {
    /// The sentence BigQuery rejects it with, reported as an invalid value.
    Rejected(String),
    /// An option value check this analyzer does not model may reject it first.
    Unmodelled,
}

/// How BigQuery rejects a procedure in `language`, a language a Spark procedure takes, with a
/// non-empty definition body when `has_body`, Spark as its engine and no connection. `is_set`
/// tells whether an option, by its lower-case name, is set to a value other than `NULL`.
///
/// A Java or Scala procedure runs a main class or a main file and a Python procedure its body or
/// a main file; those rules apply before every option value check, and the missing
/// connection after all of them.
pub(crate) fn spark_procedure_without_a_connection(
    language: &str,
    has_body: bool,
    is_set: impl Fn(&str) -> bool,
) -> SparkProcedureWithoutAConnection {
    use SparkProcedureWithoutAConnection::{Rejected, Unmodelled};
    let language = language.to_ascii_uppercase();
    if language == "PYTHON" {
        if has_body == is_set("main_file_uri") {
            return Rejected(format!(
                "Exactly one of the definition body or the main file URI must exist for language \
                 {language}."
            ));
        }
        if !has_body {
            return Unmodelled;
        }
        if is_set("main_class") {
            return Rejected(format!("Main class cannot be set for language {language}."));
        }
        // These values have format checks of their own, which this analyzer does not model.
        if [
            "runtime_version",
            "archive_uris",
            "file_uris",
            "jar_uris",
            "py_file_uris",
        ]
        .into_iter()
        .any(is_set)
        {
            return Unmodelled;
        }
        return Rejected("Connection is required to create a spark procedure".to_string());
    }
    if has_body {
        return Rejected(format!(
            "Definition body is not supported for language {language}."
        ));
    }
    // A Java procedure's Python files are checked before the main class rule.
    if is_set("py_file_uris") {
        return Unmodelled;
    }
    if is_set("main_class") == is_set("main_file_uri") {
        return Rejected(format!(
            "Exactly one of the main class or the main file URI must exist for language \
             {language}."
        ));
    }
    Unmodelled
}

pub(crate) fn language_is_unsupported(language: &str) -> String {
    format!("Language \"{language}\" is unsupported")
}

pub(crate) fn language_is_unsupported_for_an_aggregate(language: &str) -> String {
    format!("CREATE AGGREGATE FUNCTION with language {language} is not supported")
}
