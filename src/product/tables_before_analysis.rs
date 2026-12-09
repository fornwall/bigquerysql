use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::error::Error;
use crate::product::ddl_option::OptionSite;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadingStatement {
    Query,
    CreateTableAsSelect,
    View,
    MaterializedView,
}

pub(crate) struct TablesLookedUpFirst<'a> {
    pub(crate) statement: ReadingStatement,
    pub(crate) query: &'a ast::Query,
    pub(crate) recursive_self_reference: Option<&'a ast::PathExpression>,
}

/// BigQuery extracts the table names a statement reads before it analyzes the statement, and
/// rejects there the first string literal standing for a table. The resolver rejects each such
/// literal it reaches, so only a failing statement can hold one; its first literal's error
/// then replaces `failure`.
pub(crate) fn string_literal_table_rejected_first(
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

pub(crate) fn tables_looked_up_before_analysis(
    stmt: &ast::Statement,
) -> Option<TablesLookedUpFirst<'_>> {
    if let ast::StatementKind::Hinted(hinted) = &stmt.kind {
        return tables_looked_up_before_analysis(&hinted.statement);
    }
    let (statement, query, recursive_self_reference) = match &stmt.kind {
        ast::StatementKind::Query(statement) => (ReadingStatement::Query, &statement.query, None),
        ast::StatementKind::CreateTable(create) if create.scope == ast::CreateScope::Default => (
            ReadingStatement::CreateTableAsSelect,
            create.query.as_ref()?,
            None,
        ),
        ast::StatementKind::CreateView(create) if create.scope == ast::CreateScope::Default => {
            let statement = match create.kind {
                ast::ViewKind::View => ReadingStatement::View,
                ast::ViewKind::Materialized => ReadingStatement::MaterializedView,
                ast::ViewKind::Approx => return None,
            };
            let recursive_self_reference = create.recursive.then_some(&create.name);
            (statement, create.query.as_ref()?, recursive_self_reference)
        }
        _ => return None,
    };
    Some(TablesLookedUpFirst {
        statement,
        query,
        recursive_self_reference,
    })
}

pub(crate) fn kms_keys_read_before_analysis(stmt: &ast::Statement) -> Vec<&ast::OptionsEntry> {
    if let ast::StatementKind::Hinted(hinted) = &stmt.kind {
        return kms_keys_read_before_analysis(&hinted.statement);
    }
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
) -> Option<(&ast::OptionsEntry, OptionSite)> {
    let (options, site) = match &stmt.kind {
        ast::StatementKind::CreateSchema(create) if !create.is_or_replace => {
            (create.options.as_ref()?, OptionSite::Schema)
        }
        ast::StatementKind::CreateExternalSchema(create) if !create.is_or_replace => {
            (&create.options, OptionSite::ExternalSchema)
        }
        ast::StatementKind::Undrop(undrop) => (undrop.options.as_ref()?, OptionSite::UndropSchema),
        _ => return None,
    };
    let entry = options
        .entries
        .iter()
        .rev()
        .find(|entry| entry.name.as_str().eq_ignore_case("location"))?;
    Some((entry, site))
}

pub(crate) fn invalid_location(text: &str) -> String {
    format!("Invalid location '{text}'")
}

pub(crate) fn unrecognized_location_name(name: &str) -> String {
    failed_to_set_location(&format!("Unrecognized name: {name}"))
}

pub(crate) fn failed_to_set_location(rejection: &str) -> String {
    format!(
        "{rejection}; {}",
        crate::product::option_setting::failed_to_set("location")
    )
}
