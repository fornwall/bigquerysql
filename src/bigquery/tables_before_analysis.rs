use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::ast::catalog_paths::CatalogTablePath;
use crate::ast::visit::Node;
use crate::bigquery::clauses::{clause_error, missing_connection};
use crate::error::Error;

/// The tables that BigQuery looks up before it analyzes a statement.
pub(crate) struct TableLookup<'a> {
    /// The statement, or the part of it, whose queries read tables.
    pub(crate) reader: Node<'a>,
    /// The tables that the statement names beside those that its queries read.
    pub(crate) named: Vec<CatalogTablePath<'a>>,
}

impl<'a> TableLookup<'a> {
    pub(crate) fn of(reader: Node<'a>) -> Self {
        TableLookup {
            reader,
            named: Vec::new(),
        }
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

/// The tables that BigQuery looks up before it analyzes `stmt`, in the order of their paths,
/// unless it refuses the statement or evaluates its options first.
pub(crate) fn tables_looked_up_before_analysis(stmt: &ast::Statement) -> Option<TableLookup<'_>> {
    use ast::StatementKind as S;
    let stmt = stmt.unhinted();
    let scope = match &stmt.kind {
        S::CreateTable(create) => create.scope,
        S::CreateExternalTable(create) => create.scope,
        S::CreateView(create) => create.scope,
        S::CreateFunction(create) => create.scope,
        S::CreateTableFunction(create) => create.scope,
        _ => ast::CreateScope::Default,
    };
    if scope != ast::CreateScope::Default || clause_error(stmt).is_some() {
        return None;
    }
    match &stmt.kind {
        S::CreateTable(create) if missing_connection(create).is_some() => return None,
        S::CreateView(create) if create.kind == ast::ViewKind::Approx => return None,
        S::CreateSnapshotTable(create) if create.is_or_replace => return None,
        S::CreateSchema(create) if create.is_or_replace => return None,
        S::Query(_)
        | S::CreateTable(_)
        | S::CreateExternalTable(_)
        | S::CreateSnapshotTable(_)
        | S::CreateView(_)
        | S::CreateFunction(_)
        | S::CreateTableFunction(_)
        | S::CreateSchema(_)
        | S::CreateIndex(_)
        | S::CreateRowAccessPolicy(_)
        | S::Alter(_)
        | S::Insert(_)
        | S::Update(_)
        | S::Delete(_)
        | S::Merge(_)
        | S::Truncate(_)
        | S::LoadData(_) => {}
        _ => return None,
    }
    Some(TableLookup {
        reader: Node::Statement(stmt),
        named: tables_named_beside_queries(stmt),
    })
}

/// The tables that `stmt` names, whether or not BigQuery looks them up before the analysis.
pub(crate) fn tables_named_by(stmt: &ast::Statement) -> Vec<CatalogTablePath<'_>> {
    let stmt = stmt.unhinted();
    let mut tables = tables_named_beside_queries(stmt);
    tables.extend(Node::Statement(stmt).catalog_table_paths());
    tables
}

fn tables_named_beside_queries(stmt: &ast::Statement) -> Vec<CatalogTablePath<'_>> {
    use ast::StatementKind as S;
    let mut named = Vec::new();
    let mut add = |path, for_system_time| {
        named.push(CatalogTablePath {
            path,
            for_system_time,
            is_argument: false,
        });
    };
    match &stmt.kind {
        S::CreateTable(create) => {
            if let Some(path) = &create.like_path {
                add(path, None);
            }
            if let Some(source) = &create.clone_from {
                add(&source.path, source.for_system_time.as_ref());
            }
            if let Some(source) = &create.copy_from {
                add(&source.path, source.for_system_time.as_ref());
            }
        }
        S::CreateSnapshotTable(create) => {
            let source = &create.clone_from;
            add(&source.path, source.for_system_time.as_ref());
        }
        S::CreateIndex(create) => add(&create.target, None),
        S::CreateRowAccessPolicy(create) => add(&create.target, None),
        S::Alter(alter) if alter.object == ast::AlterObject::Table && !alter.is_if_exists => {
            if alter.actions.iter().any(changes_a_column_or_key) {
                add(&alter.name, None);
            }
        }
        _ => {
            if let Some(target) = stmt.dml_target_path() {
                add(target, None);
            }
        }
    }
    if matches!(
        stmt.kind,
        S::CreateTable(_) | S::CreateExternalTable(_) | S::Alter(_)
    ) {
        for node in Node::Statement(stmt).descendants() {
            if let Node::ForeignKeyReference(reference) = node {
                add(&reference.path, None);
            }
        }
    }
    named
}

/// Whether an action of `ALTER TABLE` needs the columns or the keys of the table.
fn changes_a_column_or_key(action: &ast::AlterAction) -> bool {
    use ast::AlterAction as A;
    matches!(
        action,
        A::AddColumn(_)
            | A::DropColumn { .. }
            | A::RenameColumn { .. }
            | A::AlterColumn(_)
            | A::AddConstraint { .. }
            | A::DropConstraint { .. }
            | A::DropPrimaryKey { .. }
    )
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
        ast::StatementKind::LoadData(load) => &load.options,
        _ => return Vec::new(),
    };
    options
        .iter()
        .flatten()
        .filter(|entry| entry.name.as_str().eq_ignore_case("kms_key_name"))
        .collect()
}

pub(crate) fn invalid_location(text: &str) -> String {
    format!("Invalid location '{text}'")
}

#[cfg(test)]
mod tests {
    use super::tables_named_by;

    #[test]
    fn a_statement_names_tables_beside_those_that_its_queries_read() {
        for (sql, expected) in [
            (
                "SELECT * FROM d.a, UNNEST(a.x) JOIN d.b USING (k)",
                "d.a d.b",
            ),
            ("WITH a AS (SELECT * FROM d.b) SELECT * FROM a", "d.b"),
            ("ASSERT EXISTS(SELECT * FROM d.a)", "d.a"),
            ("INSERT INTO d.a SELECT * FROM d.b", "d.a d.b"),
            ("CREATE TABLE d.a LIKE d.b AS SELECT * FROM d.c", "d.b d.c"),
            (
                "CREATE TABLE d.a (k INT64 REFERENCES d.b(k) NOT ENFORCED)",
                "d.b",
            ),
            ("CREATE SEARCH INDEX i ON d.a(k)", "d.a"),
            ("ALTER TABLE d.a DROP COLUMN k", "d.a"),
            ("ALTER TABLE d.a SET OPTIONS (description = 'd')", ""),
            ("DROP TABLE d.a", ""),
        ] {
            let statement = crate::parse(sql).expect(sql);
            let tables = tables_named_by(&statement);
            let names: Vec<_> = tables.iter().map(|table| table.path.to_sql()).collect();
            assert_eq!(names.join(" "), expected, "{sql}");
        }
    }
}
