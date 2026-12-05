use std::sync::{Arc, LazyLock};

use crate::ParsedIn;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::product::resource::is_a_label_character;
use crate::product::unicode::is_lowercase_or_other_letter;
use crate::types::{StructField, Type};

/// A BigQuery system variable, such as `@@time_zone` or `@@error.message`.
#[derive(Debug)]
pub struct SystemVariable {
    path: &'static [&'static str],
    support: SystemVariableSupport,
}

/// Whether a script can assign a system variable, and the variable's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemVariableSupport {
    /// `SET @@name = ...` assigns it.
    Writable(Type),
    /// Assigning it is refused as an assignment to a read-only variable.
    ReadOnly(Type),
    /// Readable, but assigning it is refused as if the variable did not exist, as for
    /// `@@current_job_id`.
    ReadOnlyAndAbsentFromTheWriteCatalog(Type),
}

impl SystemVariable {
    /// The lower-case name without `@@`, such as `["error", "message"]`.
    pub fn name_path(&self) -> &'static [&'static str] {
        self.path
    }

    /// Whether the variable is assignable, and its type.
    pub fn support(&self) -> &SystemVariableSupport {
        &self.support
    }

    /// The variable's type.
    pub fn ty(&self) -> &Type {
        match &self.support {
            SystemVariableSupport::Writable(ty)
            | SystemVariableSupport::ReadOnly(ty)
            | SystemVariableSupport::ReadOnlyAndAbsentFromTheWriteCatalog(ty) => ty,
        }
    }

    pub(crate) fn folds_in_script_dry_run(&self) -> bool {
        self.path == ["time_zone"]
    }
}

fn error_stack_trace_type() -> Type {
    Type::Array(Arc::new(Type::Struct(Arc::new(vec![
        StructField::named("line", Type::Int64),
        StructField::named("column", Type::Int64),
        StructField::named("filename", Type::String),
        StructField::named("location", Type::String),
    ]))))
}

static SYSTEM_VARIABLES: LazyLock<Vec<SystemVariable>> = LazyLock::new(|| {
    use SystemVariableSupport::{ReadOnly, ReadOnlyAndAbsentFromTheWriteCatalog, Writable};
    let variable = |path, support| SystemVariable { path, support };
    vec![
        variable(&["dataset_id"], Writable(Type::String)),
        variable(&["time_zone"], Writable(Type::String)),
        variable(&["location"], Writable(Type::String)),
        variable(&["query_label"], Writable(Type::String)),
        variable(&["reservation"], Writable(Type::String)),
        variable(&["project_id"], ReadOnly(Type::String)),
        variable(&["session_id"], ReadOnly(Type::String)),
        variable(&["last_job_id"], ReadOnly(Type::String)),
        variable(&["row_count"], ReadOnly(Type::Int64)),
        variable(
            &["current_job_id"],
            ReadOnlyAndAbsentFromTheWriteCatalog(Type::String),
        ),
        variable(&["error", "message"], ReadOnly(Type::String)),
        variable(&["error", "statement_text"], ReadOnly(Type::String)),
        variable(&["error", "formatted_stack_trace"], ReadOnly(Type::String)),
        variable(
            &["error", "stack_trace"],
            ReadOnly(error_stack_trace_type()),
        ),
        variable(&["script", "job_id"], ReadOnly(Type::String)),
        variable(&["script", "creation_time"], ReadOnly(Type::Timestamp)),
        variable(&["script", "bytes_processed"], ReadOnly(Type::Int64)),
        variable(&["script", "bytes_billed"], ReadOnly(Type::Int64)),
        variable(&["script", "slot_ms"], ReadOnly(Type::Int64)),
        variable(&["script", "num_child_jobs"], ReadOnly(Type::Int64)),
    ]
});

/// The system variable `@@path`, matched case-insensitively; `None` if BigQuery has no
/// such variable.
pub fn lookup(path: &[&str]) -> Option<&'static SystemVariable> {
    let variables: &'static [SystemVariable] = &SYSTEM_VARIABLES;
    variables
        .iter()
        .find(|variable| crate::ascii::same_names(variable.path, path))
}

fn unrecognized_name(path: &[&str], span: Span) -> Error {
    let first = path.first().copied().unwrap_or_default();
    Error::name_not_found(
        Some(span),
        format!("Unrecognized name: @@{}", to_identifier_literal(first)),
    )
}

pub(crate) fn resolve(path: &[&str], span: Span) -> Result<&'static SystemVariable> {
    lookup(path).ok_or_else(|| unrecognized_name(path, span))
}

fn written_path(variable: &ast::Expr) -> (Vec<&str>, Span) {
    match variable {
        ast::Expr::SystemVariable { path, span } => {
            (path.names.iter().map(|n| n.name.as_str()).collect(), *span)
        }
        other => (Vec::new(), other.span()),
    }
}

/// The system variable a `SET @@name = ...` assigns, or the `System variable not found`
/// error at the variable. A read-only variable is returned; the caller refuses it with
/// [`assignment_to_read_only`].
pub fn assignment_target(variable: ParsedIn<'_, ast::Expr>) -> Result<&'static SystemVariable> {
    let (names, span) = written_path(variable.node);
    match lookup(&names) {
        Some(found)
            if !matches!(
                found.support,
                SystemVariableSupport::ReadOnlyAndAbsentFromTheWriteCatalog(_)
            ) =>
        {
            Ok(found)
        }
        _ => Err(Error::name_not_found(
            Some(span),
            format!("System variable not found: @@{}", names.join(".")),
        )
        .with_source(variable.sql)),
    }
}

/// Whether `text` is a valid dataset ID: 1 to 1024 ASCII letters, digits and
/// underscores.
pub fn dataset_id_is_valid(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= 1024
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn refused_at_the_variable(variable: ParsedIn<'_, ast::Expr>, message: String) -> Error {
    let (_, span) = written_path(variable.node);
    Error::invalid_clause(Some(span), message).with_source(variable.sql)
}

fn refused_at_the_value(value: ParsedIn<'_, ast::Expr>, message: impl Into<String>) -> Error {
    Error::invalid_clause(Some(value.node.unparenthesized().span()), message).with_source(value.sql)
}

/// The error for assigning the invalid dataset ID `text` to `@@dataset_id`, at the
/// variable.
pub fn invalid_dataset_id(variable: ParsedIn<'_, ast::Expr>, text: &str) -> Error {
    refused_at_the_variable(
        variable,
        format!(
            "Invalid dataset ID '{text}'. Invalid dataset ID: {text}. Dataset IDs must be \
             alphanumeric (plus underscores) and must be at most 1024 characters long"
        ),
    )
}

/// The error for assigning the unknown time zone `text` to `@@time_zone`, at the value.
pub fn invalid_time_zone(value: ParsedIn<'_, ast::Expr>, text: &str) -> Error {
    refused_at_the_value(value, format!("Invalid timezone: {text}"))
}

const MULTI_REGION_LOCATIONS: &[&str] = &["EU", "US"];

const REGION_LOCATIONS: &[&str] = &[
    "africa-south1",
    "asia-east1",
    "asia-east2",
    "asia-northeast1",
    "asia-northeast2",
    "asia-northeast3",
    "asia-south1",
    "asia-south2",
    "asia-southeast1",
    "asia-southeast2",
    "asia-southeast3",
    "australia-southeast1",
    "australia-southeast2",
    "europe-central2",
    "europe-north1",
    "europe-north2",
    "europe-southwest1",
    "europe-west1",
    "europe-west10",
    "europe-west12",
    "europe-west2",
    "europe-west3",
    "europe-west4",
    "europe-west6",
    "europe-west8",
    "europe-west9",
    "me-central1",
    "me-central2",
    "me-west1",
    "northamerica-northeast1",
    "northamerica-northeast2",
    "northamerica-south1",
    "southamerica-east1",
    "southamerica-west1",
    "us-central1",
    "us-central2",
    "us-east1",
    "us-east4",
    "us-east5",
    "us-south1",
    "us-west1",
    "us-west2",
    "us-west3",
    "us-west4",
];

/// The canonical spelling of a BigQuery location, such as `US` or `europe-west1`,
/// matched case-insensitively; `None` for an unknown location.
pub fn canonical_location(text: &str) -> Option<&'static str> {
    MULTI_REGION_LOCATIONS
        .iter()
        .chain(REGION_LOCATIONS)
        .find(|known| known.eq_ignore_ascii_case(text))
        .copied()
}

/// The location a script selects by starting with `SET @@location = '...'` and a known
/// location; `None` otherwise.
pub fn initial_script_location(script: ParsedIn<'_, ast::Script>) -> Option<&'static str> {
    let first = script.node.statements.statements.first()?;
    let ast::StatementKind::SystemVariableAssignment(assignment) = &first.kind else {
        return None;
    };
    let variable = crate::service::system_variable::assignment_target(ParsedIn::new(
        &assignment.variable,
        script.sql,
    ))
    .ok()?;
    if variable.name_path() != ["location"] {
        return None;
    }
    let ast::Expr::StringLiteral { value, .. } = assignment.value.unparenthesized() else {
        return None;
    };
    canonical_location(value)
}

/// The [`canonical_location`] of `text`, or `text` itself if it is not a known location.
pub fn canonical_or_given_location(text: &str) -> &str {
    canonical_location(text).unwrap_or(text)
}

/// The error for assigning the unknown location `text` to `@@location`, at the value.
pub fn invalid_location(value: ParsedIn<'_, ast::Expr>, text: &str) -> Error {
    refused_at_the_value(
        value,
        crate::product::tables_before_analysis::invalid_location(text),
    )
}

/// The error for assigning `@@location` anything but a string literal, at the value.
pub fn location_needs_a_string_literal(value: ParsedIn<'_, ast::Expr>) -> Error {
    refused_at_the_value(
        value,
        "System variable @@location can only be set using a string literal",
    )
}

const QUERY_LABEL_LIST_RULE: &str = "Query labels must be lowercase alphanumeric (plus underscores and dashes) key:value pairs \
     and can be separated by a comma. Label keys must start with a letter";

/// Normalizes a `@@query_label` value, a comma-separated list of `key:value` pairs, to
/// the form BigQuery reports (`key: value` pairs joined by `, `), or returns the error
/// BigQuery reports, without a position, for an invalid list.
pub fn normalized_query_label_list(text: &str) -> Result<String> {
    query_label_pairs(text).map_err(|why| {
        Error::invalid_clause(None, format!("Invalid query label list '{text}'. {why}"))
    })
}

fn query_label_pairs(text: &str) -> std::result::Result<String, String> {
    let mut keys: Vec<&str> = Vec::new();
    let mut pairs: Vec<String> = Vec::new();
    for pair in text.split(',') {
        let Some((key, value)) = pair.split_once(':') else {
            return Err(QUERY_LABEL_LIST_RULE.to_owned());
        };
        let (key, value) = (key.trim(), value.trim());
        if !key.starts_with(is_lowercase_or_other_letter)
            || !key.chars().all(is_a_label_character)
            || !value.chars().all(is_a_label_character)
        {
            return Err(QUERY_LABEL_LIST_RULE.to_owned());
        }
        if keys.contains(&key) {
            return Err(format!("Duplicate label '{key}'"));
        }
        keys.push(key);
        pairs.push(format!("{key}: {value}"));
    }
    Ok(pairs.join(", "))
}

/// The error for assigning a read-only system variable, at the variable.
pub fn assignment_to_read_only(variable: ParsedIn<'_, ast::Expr>) -> Error {
    let (names, _) = written_path(variable.node);
    refused_at_the_variable(
        variable,
        format!(
            "Assignment to read-only system variable @@{}",
            names.join(".")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_label_reads_letters_as_a_resource_label_does() {
        for (written, verdict) in [
            ("é:x", Ok("é: x")),
            ("k:é", Ok("k: é")),
            ("中:a٣", Ok("中: a٣")),
            ("a-b_1:c-d_2", Ok("a-b_1: c-d_2")),
            ("É:x", Err(QUERY_LABEL_LIST_RULE)),
            ("k:Ω", Err(QUERY_LABEL_LIST_RULE)),
            ("K:V", Err(QUERY_LABEL_LIST_RULE)),
            ("1a:b", Err(QUERY_LABEL_LIST_RULE)),
            ("a\u{216b}:x", Ok("a\u{216b}: x")),
            ("\u{1c6}:x", Ok("\u{1c6}: x")),
            ("a\u{2b0}:x", Err(QUERY_LABEL_LIST_RULE)),
            ("k:\u{915}\u{941}", Err(QUERY_LABEL_LIST_RULE)),
            ("k:x\u{1c5}", Err(QUERY_LABEL_LIST_RULE)),
        ] {
            assert_eq!(
                normalized_query_label_list(written).map_err(|error| error.bigquery_string()),
                verdict
                    .map(str::to_owned)
                    .map_err(|why| format!("Invalid query label list '{written}'. {why}")),
                "real_bigquery executions 2026-10-14 of `SET @@query_label = '{written}'; SELECT \
                 1` against bigquerytest-503519, and the measured ASCII cases of \
                 system-variables.yml",
            );
        }
    }
}
