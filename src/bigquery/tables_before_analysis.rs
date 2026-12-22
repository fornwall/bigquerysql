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
/// reports there the first table that is [not supported](unsupported_table). The resolver
/// reports each such table it reaches, so only a failing statement can have one; the error for
/// its first one then replaces `failure`.
pub(crate) fn unsupported_table_error_or(
    stmt: &ast::Statement,
    src: &str,
    failure: Error,
) -> Error {
    match Node::Statement(stmt).first_unsupported_table() {
        Some(error) => error.with_source(src),
        None => failure,
    }
}

/// Why BigQuery refuses the table that `node` names, if it is a string literal or has a version
/// other than `FOR SYSTEM_TIME AS OF`.
pub(crate) fn unsupported_table(node: Node<'_>) -> Option<Error> {
    let (literal, at_version, for_version) = match node {
        Node::TablePathExpression(table) => {
            let literal = match &table.base {
                ast::TablePathBase::StringLiteral(literal) => Some(literal),
                _ => None,
            };
            (
                literal,
                table.at_version.as_ref(),
                table.for_system_time.as_deref(),
            )
        }
        Node::TableClause(table) => match &table.source {
            ast::TableClauseSource::StringLiteral(literal) => (Some(literal), None, None),
            ast::TableClauseSource::PathWithVersion(path) => (None, Some(&path.version), None),
            _ => return None,
        },
        _ => return None,
    };
    if let Some(literal) = literal {
        let message = "String literal table references are not supported";
        return Some(invalid!(literal.span(), "{message}"));
    }
    if let Some(at) = at_version {
        let message = "AT versioning clause on tables is not supported";
        return Some(invalid!(at.span, "{message}"));
    }
    unsupported_version(for_version?)
}

/// Why BigQuery refuses a table version other than `FOR SYSTEM_TIME AS OF`.
pub(crate) fn unsupported_version(version: &ast::ForVersionClause) -> Option<Error> {
    let version_type = version.version_type;
    (version_type != ast::VersionType::SystemTime).then(|| {
        invalid!(
            version.span,
            "FOR {} AS OF is not supported",
            version_type.label()
        )
    })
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
        .flatten()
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
