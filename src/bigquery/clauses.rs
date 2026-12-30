//! What BigQuery refuses in the clauses of a statement from their text alone, ahead of the names in
//! the statement.

use super::model;
use crate::ascii::AsciiCase as _;
use crate::ast::{
    ConnectionClause, CreateScope, CreateTableStatement, Expr, Identifier, OptionsEntry, Statement,
    StatementKind, WithConnectionClause,
};
use crate::bigquery::DdlVerb;
use crate::bigquery::path::is_temporary_table_path;
use crate::bigquery::routine_language::{PYTHON, is_spark_language};
use crate::error::Error;

/// The clause of `statement`, unless the analysis reports something else before it: that BigQuery
/// has no temporary object of the kind, or what is wrong with a table function that is not in
/// Python.
fn with_connection(statement: &Statement) -> Option<&WithConnectionClause> {
    use CreateScope::Temporary;
    let clause = match &statement.unhinted().kind {
        StatementKind::CreateTable(create) => &create.with_connection,
        StatementKind::CreateExternalTable(create) if create.scope != Temporary => {
            &create.with_connection
        }
        StatementKind::CreateExternalSchema(create) => &create.with_connection,
        StatementKind::CreateModel(create) if create.is_remote => &create.with_connection,
        StatementKind::CreateFunction(create) => &create.connection,
        StatementKind::CreateTableFunction(create)
            if create.scope != Temporary && is_python(create.language.as_ref()) =>
        {
            &create.with_connection
        }
        StatementKind::CreateProcedure(create) if create.scope != Temporary => &create.connection,
        StatementKind::ExportData(export) => &export.with_connection,
        StatementKind::LoadData(load) => &load.with_connection,
        _ => return None,
    };
    clause.as_ref()
}

pub(crate) fn is_python(language: Option<&Identifier>) -> bool {
    language.is_some_and(|language| language.as_str().eq_ignore_case(PYTHON))
}

/// The clause with the connection that BigQuery finds before it analyzes `statement`, unless the
/// clause has no place there. It finds that of a SQL procedure later.
pub(crate) fn connection_found_before_analysis(
    statement: &Statement,
    in_script_or_session: bool,
) -> Option<&WithConnectionClause> {
    let clause = with_connection(statement)?;
    let is_qualified =
        |name, scope| scope == CreateScope::Temporary && !is_temporary_table_path(name);
    match &statement.unhinted().kind {
        StatementKind::ExportData(_) => return None,
        StatementKind::CreateExternalSchema(create) if create.is_or_replace => return None,
        StatementKind::CreateFunction(create) if create.scope == CreateScope::Temporary => {
            return None;
        }
        StatementKind::CreateTable(create) if is_qualified(&create.name, create.scope) => {
            return None;
        }
        StatementKind::CreateModel(create) if is_qualified(&create.name, create.scope) => {
            return None;
        }
        StatementKind::LoadData(load) if load.is_temp && !in_script_or_session => return None,
        StatementKind::CreateProcedure(create) => {
            let language = create.language.as_ref()?;
            is_spark_language(language.as_str()).then_some(())?;
        }
        _ => {}
    }
    Some(clause)
}

/// The error of a `WITH CONNECTION` clause that writes the connection out.
pub(crate) fn unnamed_connection(statement: &Statement) -> Option<Error> {
    let clause = with_connection(statement)?;
    if let StatementKind::CreateFunction(create) = &statement.unhinted().kind
        && is_python(create.language.as_ref())
    {
        return None;
    }
    connection_name(&clause.connection).err()
}

/// The name in a connection clause, or the error of one that writes the connection out.
pub(crate) fn connection_name(clause: &ConnectionClause) -> Result<&Expr, Error> {
    clause.name().ok_or_else(|| {
        invalid!(
            clause.span,
            "Multiple connections in CONNECTION clause is not supported"
        )
    })
}

/// The error of the clauses of `statement`, which BigQuery reads once it has set the options.
pub(crate) fn clause_error(statement: &Statement) -> Option<Error> {
    match &statement.unhinted().kind {
        StatementKind::CreateTable(create) => IcebergTable::of(create)?.config_error(),
        StatementKind::CreateModel(create) => model::clause_error(create),
        StatementKind::CreateIndex(create) => {
            match create
                .index_type
                .check_statement(DdlVerb::Create, create.span)
            {
                Ok(kind) => kind.unsupported_create_clause(create),
                Err(error) => Some(error),
            }
        }
        StatementKind::Alter(alter) => crate::analyzer::alter::statement_error(alter),
        StatementKind::Truncate(truncate) => truncate.where_expr.as_ref().map(|_| {
            invalid!(
                truncate.span,
                "TRUNCATE TABLE with WHERE clause is not supported."
            )
        }),
        StatementKind::LoadData(load) => {
            let mut options = load.options.iter().flatten();
            options.any(is_iceberg_option).then(|| {
                invalid!(
                    "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported."
                )
            })
        }
        _ => None,
    }
}

fn is_iceberg_option(entry: &OptionsEntry) -> bool {
    let mut names = ["file_format", "storage_uri", "table_format"].iter();
    names.any(|name| entry.name.name.eq_ignore_case(name))
        && !matches!(entry.value, Expr::NullLiteral { .. })
}

/// The error of a `CREATE TABLE` with a storage URI alone, which BigQuery reports once it has
/// checked the name of the table.
pub(crate) fn missing_connection(create: &CreateTableStatement) -> Option<Error> {
    let table = IcebergTable::of(create)?;
    (table.has_storage_uri && !table.has_connection).then(|| {
        invalid!(
            "BigQuery tables for Apache Iceberg requires one connection specified by WITH \
             CONNECTION clause."
        )
    })
}

/// What `CREATE TABLE` says of a table for Apache Iceberg, which has a connection and a storage
/// URI.
struct IcebergTable<'a> {
    has_connection: bool,
    has_storage_uri: bool,
    managed_type: &'a str,
}

impl<'a> IcebergTable<'a> {
    /// `None` if an option is set to an expression.
    fn of(create: &'a CreateTableStatement) -> Option<Self> {
        let mut table = IcebergTable {
            has_connection: create.with_connection.is_some(),
            has_storage_uri: false,
            managed_type: "",
        };
        for option in create.options.iter().flatten() {
            let name = option.name.as_str();
            let is_storage_uri = name.eq_ignore_case("storage_uri");
            if !is_storage_uri && !name.eq_ignore_case("managed_table_type") {
                continue;
            }
            match &option.value {
                Expr::StringLiteral { value, .. } if is_storage_uri => {
                    table.has_storage_uri = !value.is_empty();
                }
                Expr::StringLiteral { value, .. } => table.managed_type = value,
                Expr::NullLiteral { .. } => {}
                _ => return None,
            }
        }
        Some(table)
    }

    fn config_error(&self) -> Option<Error> {
        let is_biglake = self.managed_type.eq_ignore_case("BIGLAKE") || self.has_connection;
        if self.managed_type.eq_ignore_case("NATIVE") && (is_biglake || self.has_storage_uri) {
            return Some(invalid!(
                "Managed table type NATIVE is not supported when BigLake config is present."
            ));
        }
        (is_biglake && !self.has_storage_uri).then(|| {
            invalid!(
                "BigLake config must have storage_uri specified when specifying \
                 managed_table_type='BIGLAKE' or WITH CONNECTION clause."
            )
        })
    }
}
