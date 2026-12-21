use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::Error;

/// The query of a statement whose tables BigQuery looks up before it analyzes the statement.
pub(crate) struct TableLookup<'a> {
    pub(crate) query: &'a ast::Query,
    /// The kind of view the statement creates from the query, if it creates one.
    pub(crate) view_kind: Option<ast::ViewKind>,
    /// The name of a recursive view, which its query may read.
    pub(crate) recursive_view: Option<&'a ast::PathExpression>,
}

/// BigQuery extracts the table names a statement reads before it analyzes the statement, and
/// reports there the first string literal in place of a table. The resolver reports each such
/// literal it reaches, so only a failing statement can have one; the error for its first one
/// then replaces `failure`.
pub(crate) fn string_literal_table_error_or(
    stmt: &ast::Statement,
    src: &str,
    failure: Error,
) -> Error {
    let quoted = stmt
        .span
        .text(src)
        .bytes()
        .any(|byte| matches!(byte, b'\'' | b'"'));
    if !quoted {
        return failure;
    }
    match Node::Statement(stmt).first_string_literal_table() {
        Some(literal) => string_literal_table(literal).with_source(src),
        None => failure,
    }
}

pub(crate) fn string_literal_table(literal: &ast::Expr) -> Error {
    Error::feature_not_enabled(
        Some(literal.span()),
        "String literal table references are not supported",
    )
}

pub(crate) fn tables_looked_up_before_analysis(stmt: &ast::Statement) -> Option<TableLookup<'_>> {
    let (query, view_kind, recursive_view) = match &stmt.unhinted().kind {
        ast::StatementKind::Query(statement) => (&statement.query, None, None),
        ast::StatementKind::CreateTable(create) if create.scope == ast::CreateScope::Default => {
            (create.query.as_ref()?, None, None)
        }
        ast::StatementKind::CreateView(create)
            if create.scope == ast::CreateScope::Default
                && create.kind != ast::ViewKind::Approx =>
        {
            let recursive_view = create.recursive.then_some(&create.name);
            (create.query.as_ref()?, Some(create.kind), recursive_view)
        }
        _ => return None,
    };
    Some(TableLookup {
        query,
        view_kind,
        recursive_view,
    })
}

pub(crate) fn kms_keys_read_before_analysis(stmt: &ast::Statement) -> Vec<&ast::OptionsEntry> {
    let stmt = stmt.unhinted();
    let options = match &stmt.kind {
        ast::StatementKind::CreateTable(create)
            if create.scope == ast::CreateScope::Default && create.query.is_some() =>
        {
            &create.options
        }
        ast::StatementKind::CreateView(create) if create.kind == ast::ViewKind::Materialized => {
            &create.options
        }
        _ => return Vec::new(),
    };
    options
        .iter()
        .flat_map(|options| &options.entries)
        .filter(|entry| entry.name.as_str().eq_ignore_case("kms_key_name"))
        .collect()
}

pub(crate) fn location_read_before_analysis(
    stmt: &ast::Statement,
) -> Option<(&ast::OptionsEntry, OptionTarget)> {
    let (options, target) = match &stmt.kind {
        ast::StatementKind::CreateSchema(create) if !create.is_or_replace => {
            (create.options.as_ref()?, OptionTarget::Schema)
        }
        ast::StatementKind::CreateExternalSchema(create) if !create.is_or_replace => {
            (&create.options, OptionTarget::ExternalSchema)
        }
        ast::StatementKind::Undrop(undrop) => {
            (undrop.options.as_ref()?, OptionTarget::UndropSchema)
        }
        _ => return None,
    };
    let entry = options
        .entries
        .iter()
        .rev()
        .find(|entry| entry.name.as_str().eq_ignore_case("location"))?;
    Some((entry, target))
}

pub(crate) fn invalid_location(text: &str) -> String {
    format!("Invalid location '{text}'")
}

pub(crate) fn unrecognized_location_name(name: &str) -> String {
    failed_to_set_location(&format!("Unrecognized name: {name}"))
}

pub(crate) fn failed_to_set_location(error: &str) -> String {
    format!(
        "{error}; {}",
        crate::bigquery::option_setting::failed_to_set("location")
    )
}
