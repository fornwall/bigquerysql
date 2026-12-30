use super::clone_or_copy::reject_conflicting_sources;
use super::columns::{
    column_attributes, column_definitions, reject_generated_columns, resolve_default_collation,
    table_constraints,
};
use super::keys::ColumnIndex;
use super::partitioning::layout_scope;
use super::query_output::{CREATE_AS_PRODUCER, DeclaredColumns, QueryOutput, QueryProducer};
use super::{create_mode_of, identifier_vector, is_temp};
use crate::analyzer::Analyzer;
use crate::analyzer::hint_or_option::option_entries;
use crate::ast;
use crate::bigquery::clauses::missing_connection;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::option_setting::option_of_unpartitioned_table;
use crate::bigquery::path::{
    SESSION_NOT_ALLOWED, is_empty_path, is_session_path, is_temporary_table_path,
};
use crate::error::{Result, Span};
use crate::lexer::keyword::to_path_literal;
use crate::resolved as r;
use crate::types::{Collation, CollationName, Type};
use std::sync::Arc;

const CREATE_EXTERNAL_TABLE: &str = "CREATE EXTERNAL TABLE";

/// The pseudo-columns of an ingestion-time partitioned table, which `PARTITION BY` can name.
const PSEUDO_COLUMNS: [(&str, Type); 2] = [
    ("_partitiondate", Type::Date),
    ("_partitiontime", Type::Timestamp),
];

pub(crate) fn reject_replacing_a_snapshot(stmt: &ast::CreateSnapshotTableStatement) -> Result<()> {
    if stmt.is_or_replace {
        reject!(
            stmt.span,
            "OR REPLACE is not allowed with CREATE SNAPSHOT TABLE."
        );
    }
    Ok(())
}

impl Analyzer<'_> {
    pub(crate) fn resolve_create_table(
        &mut self,
        stmt: &ast::CreateTableStatement,
    ) -> Result<r::Statement> {
        reject_malformed_created_name("table", &stmt.name, stmt.scope)?;
        if stmt.scope != ast::CreateScope::Temporary && is_session_path(&stmt.name) {
            reject!(stmt.name.span, "{SESSION_NOT_ALLOWED}");
        }
        if let Some(error) = missing_connection(stmt) {
            return Err(error);
        }
        let source = stmt.clone_or_copy_source();
        let snapshot = match source {
            Some(source) => self.source_snapshot(source)?,
            None => None,
        };
        reject_conflicting_sources(stmt)?;
        let (mut base, query) = self.resolve_create_table_base(&CreateTableClauses {
            statement: if stmt.query.is_some() {
                "CREATE TABLE AS SELECT"
            } else {
                "CREATE TABLE"
            },
            option_target: OptionTarget::Table,
            column_option_target: OptionTarget::Column,
            span: stmt.span,
            name: &stmt.name,
            elements: stmt.elements.as_ref(),
            options: stmt.options.as_ref(),
            collate: stmt.collate.as_ref(),
            scope: stmt.scope,
            is_or_replace: stmt.is_or_replace,
            is_if_not_exists: stmt.is_if_not_exists,
            query: stmt.query.as_ref(),
            like_path: stmt.like_path.as_ref(),
        })?;
        let storage = self.resolve_table_storage(
            &mut base,
            &StorageClauses {
                with_connection: stmt.with_connection.as_ref(),
                partition_columns: None,
                partitions: None,
                partition_by: stmt.partition_by.as_ref(),
                cluster_by: stmt.cluster_by.as_ref(),
            },
            query.is_some(),
        )?;
        let (partition_by_list, cluster_by_list) =
            (storage.partition_by_list, storage.cluster_by_list);

        if let Some(output) = query {
            self.defer_value_table_error("TABLE", output.is_value_table);
            return Ok(r::Statement::CreateTableAsSelect(
                r::CreateTableAsSelectStmt {
                    base,
                    partition_by_list,
                    cluster_by_list,
                    output_column_list: output.output_column_list,
                    query: output.scan,
                },
            ));
        }
        let scan = match source {
            Some(source) => {
                if stmt.scope != ast::CreateScope::Temporary {
                    self.report_lookup_failure(&stmt.name)?;
                }
                if !base.column_definition_list.is_empty() {
                    reject!(
                        stmt.elements.as_ref().map(|list| list.span),
                        "CREATE TABLE {} cannot define column list",
                        source.keyword()
                    );
                }
                let scan = self.resolve_clone_or_copy_source(source, snapshot)?;
                if scan.table.partitioning.is_none() {
                    self.deferred_errors.defer(
                        Before::Query,
                        option_of_unpartitioned_table(&base.option_list, &scan.table.name),
                    );
                }
                Some(scan)
            }
            None if base.like_table.is_none() && base.column_definition_list.is_empty() => {
                reject!(stmt.span, "No column definitions in CREATE TABLE");
            }
            None => None,
        };
        let (clone_from, copy_from) = match stmt.clone_from {
            Some(_) => (scan, None),
            None => (None, scan),
        };
        Ok(r::Statement::CreateTable(r::CreateTableStmt {
            base,
            clone_from,
            copy_from,
            partition_by_list,
            cluster_by_list,
        }))
    }

    pub(crate) fn resolve_create_external_table(
        &mut self,
        stmt: &ast::CreateExternalTableStatement,
    ) -> Result<r::Statement> {
        if stmt.scope == ast::CreateScope::Temporary {
            reject!(stmt.span, "CREATE TEMP EXTERNAL TABLE is not supported");
        }
        if let Some(like) = &stmt.like_path {
            reject!(like.span, "CREATE EXTERNAL TABLE LIKE is not supported");
        }
        let (mut base, _) = self.resolve_create_table_base(&CreateTableClauses {
            statement: CREATE_EXTERNAL_TABLE,
            option_target: OptionTarget::ExternalTable,
            column_option_target: OptionTarget::ExternalTableColumn,
            span: stmt.span,
            name: &stmt.name,
            elements: stmt.elements.as_ref(),
            options: Some(&stmt.options),
            collate: stmt.collate.as_ref(),
            scope: stmt.scope,
            is_or_replace: stmt.is_or_replace,
            is_if_not_exists: stmt.is_if_not_exists,
            query: None,
            like_path: None,
        })?;
        let with_partition_columns = self.resolve_with_partition_columns(
            stmt.with_partition_columns.as_ref(),
            &stmt.name,
            CREATE_EXTERNAL_TABLE,
            &base.column_definition_list,
        )?;
        base.connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
        Ok(r::Statement::CreateExternalTable(
            r::CreateExternalTableStmt {
                base,
                with_partition_columns,
            },
        ))
    }

    pub(crate) fn resolve_create_snapshot_table(
        &mut self,
        stmt: &ast::CreateSnapshotTableStatement,
    ) -> Result<r::Statement> {
        reject_replacing_a_snapshot(stmt)?;
        let create_mode = create_mode_of!(stmt, "CREATE SNAPSHOT TABLE")?;
        let source = &stmt.clone_from;
        let snapshot = self.source_snapshot(source)?;
        self.report_lookup_failure(&stmt.name)?;
        let clone_from = self.resolve_clone_or_copy_source(source, snapshot)?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::SnapshotTable)?;
        Ok(r::Statement::CreateSnapshotTable(
            r::CreateSnapshotTableStmt {
                name_path: identifier_vector(&stmt.name),
                create_mode,
                clone_from,
                option_list,
            },
        ))
    }

    /// Resolves the table that a statement creates, up to its columns and its query. The caller
    /// resolves the clauses after them.
    pub(crate) fn resolve_create_table_base(
        &mut self,
        ast: &CreateTableClauses<'_>,
    ) -> Result<(r::CreateTableBase, Option<QueryOutput>)> {
        let table_name = ast.name.to_sql();
        let default_collation = ast
            .collate
            .map(resolve_default_collation)
            .transpose()?
            .unwrap_or_default();

        let elements = ast.elements.map_or(&[][..], |list| list);
        let columns = column_definitions(elements);

        let mut column_definition_list = Vec::new();
        let mut primary_key = None;
        let mut foreign_key_list = Vec::new();
        if !columns.is_empty() {
            if let Some(like) = ast.like_path {
                reject!(
                    like.span,
                    "Cannot have both column definition list and LIKE"
                );
            }
            column_definition_list = self.resolve_column_definitions(
                &columns,
                &table_name,
                ast.statement,
                ast.column_option_target,
                &[],
            )?;
            let index = ColumnIndex::of_definitions(&column_definition_list);
            primary_key = self.resolve_primary_key(elements, &index)?;
            foreign_key_list = self.resolve_foreign_keys(elements, &index)?;
        } else if (ast.query.is_some() || ast.option_target == OptionTarget::ExternalTable)
            && let Some(word) = constraint_without_columns(elements)
        {
            reject!(
                ast.span,
                "{word} definition is only allowed with explicit column definitions in {}",
                ast.statement
            );
        }

        let like_table = match ast.like_path {
            None => None,
            Some(path) => {
                let table = self.find_table(path)?;
                column_definition_list = self.column_definitions_of(&table, &table_name);
                Some(r::LikeTable {
                    table,
                    path: path.names.join(".").into(),
                })
            }
        };

        let create_mode = create_mode_of!(ast, ast.statement)?;
        let is_temp = is_temp(ast.span, ast.scope, ast.statement)?;
        let option_list = self.resolve_options_list(ast.options, ast.option_target)?;
        if is_temp && !option_list.is_empty() {
            reject!("OPTIONS on temporary tables are not supported");
        }

        let query = match ast.query {
            None => None,
            Some(query) if column_definition_list.is_empty() => {
                let (output, definitions) = self.resolve_query_and_output_columns(
                    query,
                    "TABLE",
                    QueryProducer::Named(CREATE_AS_PRODUCER),
                    None,
                    Some(&table_name),
                )?;
                column_definition_list = definitions;
                Some(output)
            }
            Some(query) => {
                let declared = match ast.like_path {
                    Some(path) => DeclaredColumns::LikeTable(path),
                    None => DeclaredColumns::List {
                        columns: &columns,
                        span: ast.elements.map_or(ast.span, |list| list.span),
                    },
                };
                Some(self.resolve_query_into_columns(query, &column_definition_list, declared)?)
            }
        };

        if let Some(check) = table_constraints(elements).find_map(|constraint| match constraint {
            ast::TableConstraint::Check(check) => Some(check),
            _ => None,
        }) {
            reject!(check.span, "CHECK constraints are not supported");
        }

        let base = r::CreateTableBase {
            name_path: identifier_vector(ast.name),
            is_temp,
            create_mode,
            option_list,
            column_definition_list,
            pseudo_column_list: Vec::new(),
            primary_key,
            foreign_key_list,
            collation_name: default_collation,
            connection: None,
            like_table,
        };
        Ok((base, query))
    }

    /// Resolves how the new `table` is stored, and sets its connection.
    pub(crate) fn resolve_table_storage(
        &mut self,
        table: &mut r::CreateTableBase,
        clauses: &StorageClauses<'_>,
        has_query: bool,
    ) -> Result<TableStorage> {
        table.connection = self.resolve_with_connection_clause(clauses.with_connection)?;
        let has_layout = clauses.partitions.is_some()
            || clauses.partition_by.is_some()
            || clauses.cluster_by.is_some();
        if !has_layout {
            return Ok(TableStorage::default());
        }
        if !has_query {
            let producer = to_path_literal(&table.name_path);
            table.pseudo_column_list = PSEUDO_COLUMNS
                .into_iter()
                .map(|(name, ty)| self.new_column(&producer, name, ty))
                .collect();
        }
        let in_paths = clauses.partition_columns.into_iter();
        let in_paths = in_paths.flat_map(|columns| &columns.column_definition_list);
        let scope = layout_scope(
            table.column_definition_list.iter().chain(in_paths),
            &table.pseudo_column_list,
        );
        let partitions = clauses
            .partitions
            .map(|clause| self.resolve_loaded_partitions(clause, &scope))
            .transpose()?;
        let (partition_by_list, cluster_by_list) =
            self.resolve_partition_and_cluster(clauses.partition_by, clauses.cluster_by, &scope)?;
        Ok(TableStorage {
            partitions,
            partition_by_list,
            cluster_by_list,
        })
    }

    fn column_definitions_of(
        &mut self,
        table: &Arc<dyn crate::catalog::Table>,
        table_name: &str,
    ) -> Vec<r::ColumnDefinition> {
        table
            .columns
            .iter()
            .map(|column| {
                let resolved = self.new_column_with_collation(
                    table_name,
                    column.name.clone(),
                    column.ty.clone(),
                    column.collation.clone(),
                );
                r::ColumnDefinition {
                    annotations: annotations_of_copied_collation(&resolved.collation),
                    ..r::ColumnDefinition::plain(column.name.to_string(), resolved)
                }
            })
            .collect()
    }

    pub(crate) fn resolve_with_partition_columns(
        &mut self,
        clause: Option<&ast::WithPartitionColumnsClause>,
        table: &ast::PathExpression,
        statement: &'static str,
        already_defined: &[r::ColumnDefinition],
    ) -> Result<Option<r::WithPartitionColumns>> {
        let Some(clause) = clause else {
            return Ok(None);
        };
        let elements = clause.elements.as_ref().map_or(&[][..], |list| list);
        for element in elements {
            let (span, message) = match element {
                ast::TableElement::Constraint(constraint) => (
                    constraint.span(),
                    format!("{} is unsupported", constraint.node_name()),
                ),
                ast::TableElement::Column(column) => {
                    let schema = &column.schema;
                    let unsupported = if column_attributes(schema).next().is_some() {
                        "attributes"
                    } else if !option_entries(schema.options.as_ref()).is_empty() {
                        "options"
                    } else {
                        continue;
                    };
                    (
                        column.span,
                        format!(
                            "column {unsupported} are unsupported for columns in WITH PARTITION \
                             COLUMNS clause"
                        ),
                    )
                }
            };
            reject!(span, "{message}");
        }
        let columns = column_definitions(elements);
        let column_definition_list = self.resolve_column_definitions(
            &columns,
            &table.to_sql(),
            statement,
            OptionTarget::ExternalTableColumn,
            already_defined,
        )?;
        reject_generated_columns(&columns, "WITH PARTITION COLUMNS")?;
        Ok(Some(r::WithPartitionColumns {
            column_definition_list,
        }))
    }
}

/// Rejects the name of a created `object`, a table or model, ahead of the rest of its
/// statement, as BigQuery does.
pub(crate) fn reject_malformed_created_name(
    object: &str,
    name: &ast::PathExpression,
    scope: ast::CreateScope,
) -> Result<()> {
    let message = if is_empty_path(name) {
        format!("Invalid {object} name \"{name}\"")
    } else if scope == ast::CreateScope::Temporary && !is_temporary_table_path(name) {
        format!("Temporary {object}s may not be qualified")
    } else {
        return Ok(());
    };
    Err(invalid!(name.span, "{message}"))
}

fn annotations_of_copied_collation(collation: &Collation) -> Option<r::ColumnAnnotations> {
    let name = collation.scalar_name()?;
    Some(r::ColumnAnnotations {
        collation_name: CollationName::new(name),
        ..r::ColumnAnnotations::default()
    })
}

/// The clauses `CREATE TABLE`, `CREATE EXTERNAL TABLE` and `LOAD DATA` share.
pub(crate) struct CreateTableClauses<'a> {
    pub(crate) statement: &'static str,
    pub(crate) option_target: OptionTarget,
    pub(crate) column_option_target: OptionTarget,
    pub(crate) span: Span,
    pub(crate) name: &'a ast::PathExpression,
    pub(crate) elements: Option<&'a ast::TableElementList>,
    pub(crate) options: Option<&'a ast::OptionsList>,
    pub(crate) collate: Option<&'a ast::Collate>,
    pub(crate) scope: ast::CreateScope,
    pub(crate) is_or_replace: bool,
    pub(crate) is_if_not_exists: bool,
    pub(crate) query: Option<&'a ast::Query>,
    pub(crate) like_path: Option<&'a ast::PathExpression>,
}

/// The clauses that say how a table is stored.
pub(crate) struct StorageClauses<'a> {
    pub(crate) with_connection: Option<&'a ast::WithConnectionClause>,
    pub(crate) partition_columns: Option<&'a r::WithPartitionColumns>,
    pub(crate) partitions: Option<&'a ast::AuxLoadDataPartitionsClause>,
    pub(crate) partition_by: Option<&'a ast::PartitionBy>,
    pub(crate) cluster_by: Option<&'a ast::ClusterBy>,
}

#[derive(Default)]
pub(crate) struct TableStorage {
    pub(crate) partitions: Option<r::LoadedPartitions>,
    pub(crate) partition_by_list: Vec<r::Expr>,
    pub(crate) cluster_by_list: Vec<r::Expr>,
}

/// The kind of key among the constraints of a statement that defines no columns, a primary key
/// first.
fn constraint_without_columns(elements: &[ast::TableElement]) -> Option<&'static str> {
    let has = |is_kind: fn(&ast::TableConstraint) -> bool| table_constraints(elements).any(is_kind);
    if has(|constraint| matches!(constraint, ast::TableConstraint::PrimaryKey(_))) {
        Some("Primary key")
    } else if has(|constraint| matches!(constraint, ast::TableConstraint::ForeignKey(_))) {
        Some("Foreign key")
    } else {
        None
    }
}
