use crate::ascii::EqIgnoreCase as _;
use std::sync::{Arc, LazyLock};

use crate::ast;
use crate::bigquery::resource::is_label_character;
use crate::bigquery::unicode::is_lowercase_or_other_letter;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::types::{StructField, Type};

/// A BigQuery system variable, such as `@@time_zone` or `@@error.message`.
#[derive(Debug)]
pub struct SystemVariable {
    path: &'static [&'static str],
    ty: Type,
    access: Access,
}

/// What `SET @@name = ...` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Writable,
    ReadOnly,
    /// The variable can be read, but assigning it fails as if it did not exist.
    ReadOnlyAndNotFound,
}

impl SystemVariable {
    /// The lower-case name without `@@`, such as `["error", "message"]`.
    pub fn name_path(&self) -> &'static [&'static str] {
        self.path
    }

    /// The variable's type.
    pub fn ty(&self) -> &Type {
        &self.ty
    }

    /// Returns an error at `variable`, the target of a `SET`, if this variable is read-only.
    pub fn check_writable(&self, variable: &ast::Expr, sql: &str) -> Result<()> {
        if self.access == Access::Writable {
            return Ok(());
        }
        Err(assignment_error(
            variable,
            sql,
            format!(
                "Assignment to read-only system variable @@{}",
                name_path(variable).join(".")
            ),
        ))
    }

    /// The text `SET variable = value` stores in this variable, where `text` is what `value`
    /// evaluated to: a location in its canonical case, query labels normalized, and any other
    /// text unchanged. `None` is SQL `NULL`.
    ///
    /// Returns the error BigQuery reports for a value the variable does not allow.
    /// `is_time_zone` is whether a text names a time zone.
    pub fn assigned_text(
        &self,
        variable: &ast::Expr,
        value: &ast::Expr,
        sql: &str,
        text: Option<String>,
        is_time_zone: impl FnOnce(&str) -> bool,
    ) -> Result<Option<String>> {
        match (self.path, text) {
            (["dataset_id"], Some(text)) if !is_dataset_id(&text) => Err(assignment_error(
                variable,
                sql,
                format!(
                    "Invalid dataset ID '{text}'. Invalid dataset ID: {text}. Dataset IDs must \
                     be alphanumeric (plus underscores) and must be at most 1024 characters long"
                ),
            )),
            (["time_zone"], text) if !text.as_deref().is_some_and(is_time_zone) => {
                let text = text.as_deref().unwrap_or("NULL");
                Err(assignment_error(
                    value,
                    sql,
                    format!("Invalid timezone: {text}"),
                ))
            }
            (["location"], _)
                if !matches!(value.unparenthesized(), ast::Expr::StringLiteral { .. }) =>
            {
                Err(assignment_error(
                    value,
                    sql,
                    "System variable @@location can only be set using a string literal",
                ))
            }
            (["location"], Some(text)) => match canonical_location(&text) {
                Some(location) => Ok(Some(location.to_owned())),
                None => Err(assignment_error(
                    value,
                    sql,
                    crate::bigquery::tables_before_analysis::invalid_location(&text),
                )),
            },
            (["query_label"], Some(text)) => normalized_query_labels(&text).map(Some),
            (_, text) => Ok(text),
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
    use Access::{ReadOnly, ReadOnlyAndNotFound, Writable};
    let variable = |path, ty, access| SystemVariable { path, ty, access };
    vec![
        variable(&["dataset_id"], Type::String, Writable),
        variable(&["time_zone"], Type::String, Writable),
        variable(&["location"], Type::String, Writable),
        variable(&["query_label"], Type::String, Writable),
        variable(&["reservation"], Type::String, Writable),
        variable(&["project_id"], Type::String, ReadOnly),
        variable(&["session_id"], Type::String, ReadOnly),
        variable(&["last_job_id"], Type::String, ReadOnly),
        variable(&["row_count"], Type::Int64, ReadOnly),
        variable(&["current_job_id"], Type::String, ReadOnlyAndNotFound),
        variable(&["error", "message"], Type::String, ReadOnly),
        variable(&["error", "statement_text"], Type::String, ReadOnly),
        variable(&["error", "formatted_stack_trace"], Type::String, ReadOnly),
        variable(
            &["error", "stack_trace"],
            error_stack_trace_type(),
            ReadOnly,
        ),
        variable(&["script", "job_id"], Type::String, ReadOnly),
        variable(&["script", "creation_time"], Type::Timestamp, ReadOnly),
        variable(&["script", "bytes_processed"], Type::Int64, ReadOnly),
        variable(&["script", "bytes_billed"], Type::Int64, ReadOnly),
        variable(&["script", "slot_ms"], Type::Int64, ReadOnly),
        variable(&["script", "num_child_jobs"], Type::Int64, ReadOnly),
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

pub(crate) fn resolve(path: &[&str], span: Span) -> Result<&'static SystemVariable> {
    lookup(path).ok_or_else(|| {
        let first = path.first().copied().unwrap_or_default();
        Error::name_not_found(
            Some(span),
            format!("Unrecognized name: @@{}", to_identifier_literal(first)),
        )
    })
}

fn name_path(variable: &ast::Expr) -> Vec<&str> {
    match variable {
        ast::Expr::SystemVariable { path, .. } => {
            path.names.iter().map(|name| name.name.as_str()).collect()
        }
        _ => Vec::new(),
    }
}

/// The system variable a `SET @@name = ...` assigns, or the `System variable not found`
/// error at the variable. It can be read-only; see
/// [`SystemVariable::check_writable`].
pub fn assignment_target(variable: &ast::Expr, sql: &str) -> Result<&'static SystemVariable> {
    let names = name_path(variable);
    match lookup(&names) {
        Some(found) if found.access != Access::ReadOnlyAndNotFound => Ok(found),
        _ => Err(Error::name_not_found(
            Some(variable.span()),
            format!("System variable not found: @@{}", names.join(".")),
        )
        .with_source(sql)),
    }
}

/// Whether `text` is 1 to 1024 ASCII letters, digits and underscores.
fn is_dataset_id(text: &str) -> bool {
    (1..=1024).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// An error about an assignment, at its variable or its value.
fn assignment_error(at: &ast::Expr, sql: &str, message: impl Into<String>) -> Error {
    Error::invalid_clause(Some(at.span()), message).with_source(sql)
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
        .find(|known| known.eq_ignore_case(text))
        .copied()
}

/// The location a script selects by starting with `SET @@location = '...'` and a known
/// location; `None` otherwise.
pub fn initial_script_location(script: &ast::Script, sql: &str) -> Option<&'static str> {
    let first = script.statements.first()?;
    let ast::StatementKind::SystemVariableAssignment(assignment) = &first.kind else {
        return None;
    };
    let variable = assignment_target(&assignment.variable, sql).ok()?;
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

const QUERY_LABEL_LIST_RULE: &str = "Query labels must be lowercase alphanumeric (plus underscores and dashes) key:value pairs \
     and can be separated by a comma. Label keys must start with a letter";

/// Normalizes a `@@query_label` value, a comma-separated list of `key:value` pairs, to
/// the form BigQuery reports (`key: value` pairs joined by `, `), or returns the error
/// BigQuery reports, without a position, for an invalid list.
fn normalized_query_labels(text: &str) -> Result<String> {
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
            || !key.chars().all(is_label_character)
            || !value.chars().all(is_label_character)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_label_reads_letters_as_a_resource_label_does() {
        for (written, expected) in [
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
                normalized_query_labels(written).map_err(|error| error.to_string()),
                expected
                    .map(str::to_owned)
                    .map_err(|why| format!("Invalid query label list '{written}'. {why}")),
                "real_bigquery executions 2026-10-14 of `SET @@query_label = '{written}'; SELECT \
                 1` against bigquerytest-503519, and the measured ASCII cases of \
                 system-variables.yml",
            );
        }
    }
}
