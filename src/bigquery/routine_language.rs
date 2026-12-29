use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

pub(crate) const SQL: &str = "SQL";
pub(crate) const JAVASCRIPT: &str = "js";
pub(crate) const PYTHON: &str = "python";
pub(crate) const REMOTE: &str = "remote";
pub(crate) const UNDECLARED: &str = "UNDECLARED";

pub(crate) fn checks_library_while_resolving(language: &str) -> bool {
    language == JAVASCRIPT || language == PYTHON
}

/// The error for a `library` option that is neither text nor an array of it, without the place
/// that BigQuery names at its end.
pub(crate) fn library_type_error(value: &r::Expr) -> Result<Option<String>> {
    let ty = value.ty();
    let is_text = |ty: &Type| *ty == Type::String;
    if is_text(ty) || matches!(ty, Type::Array(element) if is_text(element)) {
        return Ok(None);
    }
    match value.as_literal() {
        Some(r::Value::Null) => Ok(None),
        Some(_) => Ok(Some(format!("Expected STRING or ARRAY<STRING>; got {ty}"))),
        None => Err(Error::unsupported(
            "a mistyped library option computed by an expression (BigQuery accepts it when the \
             expression evaluates to NULL)",
        )),
    }
}

/// Whether a procedure in `language` runs on the engine its options name: BigQuery's
/// Spark procedures take Python, Java or Scala, and it rejects every other non-SQL language.
pub(crate) fn is_spark_language(language: &str) -> bool {
    ["python", "java", "scala"]
        .iter()
        .any(|engine_language| language.eq_ignore_case(engine_language))
}

/// The error for setting procedure option `name`, in any case, to `NULL`; `None` if it may be
/// `NULL`.
pub(crate) fn null_procedure_option_error(name: &str) -> Option<String> {
    let option = ["strict_mode", "runtime_version"]
        .into_iter()
        .find(|option| name.eq_ignore_case(option))?;
    Some(format!(
        "NULL is not allowed for {option}; failed to set '{name}' in procedure OPTIONS"
    ))
}

/// The Spark options a SQL procedure may not set, in the order BigQuery reports them, whatever
/// their order in the statement.
const SPARK_OPTIONS: [&str; 10] = [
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

/// The error for the first Spark option a SQL procedure sets to a value other than
/// `NULL`, as `is_set` reports for each option name.
pub(crate) fn spark_option_of_sql_procedure_error(is_set: impl Fn(&str) -> bool) -> Option<String> {
    SPARK_OPTIONS
        .into_iter()
        .find(|option| is_set(option))
        .map(|option| format!("Invalid {option} option for language SQL"))
}

/// The error for a Spark procedure in `language`, with a non-empty definition body when
/// `has_body`, and no connection. `is_set` tells whether an option, by its lower-case name, is
/// set to a value other than `NULL`. `None` if BigQuery may first report an option value, with
/// an error that is not known.
///
/// A Java or Scala procedure runs a main class or a main file and a Python procedure its body or
/// a main file; those rules apply before every option value check, and the missing
/// connection after all of them.
pub(crate) fn missing_spark_connection_error(
    language: &str,
    has_body: bool,
    is_set: impl Fn(&str) -> bool,
) -> Option<String> {
    let language = language.to_upper();
    if language == "PYTHON" {
        if has_body == is_set("main_file_uri") {
            return Some(format!(
                "Exactly one of the definition body or the main file URI must exist for language \
                 {language}."
            ));
        }
        if !has_body {
            return None;
        }
        if is_set("main_class") {
            return Some(format!("Main class cannot be set for language {language}."));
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
            return None;
        }
        return Some("Connection is required to create a spark procedure".to_string());
    }
    if has_body {
        return Some(format!(
            "Definition body is not supported for language {language}."
        ));
    }
    // A Java procedure's Python files are checked before the main class rule.
    if is_set("py_file_uris") {
        return None;
    }
    if is_set("main_class") == is_set("main_file_uri") {
        return Some(format!(
            "Exactly one of the main class or the main file URI must exist for language \
             {language}."
        ));
    }
    None
}

pub(crate) fn unsupported_language(language: &str) -> String {
    format!("Language \"{language}\" is unsupported")
}

pub(crate) fn unsupported_aggregate_language(language: &str) -> String {
    format!("CREATE AGGREGATE FUNCTION with language {language} is not supported")
}

/// Whether a procedure's resolved options set `strict_mode` to `FALSE`, in which case
/// BigQuery does not check the body's statements when the procedure is created.
pub fn procedure_strict_mode_is_off(options: &[r::ResolvedOption]) -> bool {
    options.iter().any(|option| {
        option.name == "strict_mode" && option.value.as_literal() == Some(&r::Value::Bool(false))
    })
}
