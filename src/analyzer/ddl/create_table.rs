use super::clone_or_copy::reject_conflicting_sources;
use super::columns::{column_definitions, reject_generated_columns, table_constraints};
use super::partitioning::layout_scope;
use super::query_output::DeclaredColumns;
use super::*;
use crate::analyzer::hint_or_option::option_entries;
use crate::bigquery::clauses::missing_connection;
use crate::bigquery::option_setting::option_of_unpartitioned_table;
use crate::bigquery::path::{
    SESSION_NOT_ALLOWED, is_empty_path, is_session_path, is_temporary_table_path,
};
use crate::lexer::keyword::to_path_literal;
use crate::types::CollationName;

const CREATE_EXTERNAL_TABLE: &str = "CREATE EXTERNAL TABLE";

/// The pseudo-columns of an ingestion-time partitioned table, which `PARTITION BY` can name.
const PSEUDO_COLUMNS: [(&str, Type); 2] = [
    ("_partitiondate", Type::Date),
    ("_partitiontime", Type::Timestamp),
];

pub(crate) fn reject_replacing_a_snapshot(stmt: &ast::CreateSnapshotTableStatement) -> Result<()> {
    if stmt.head.is_or_replace {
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
        reject_malformed_created_name("table", &stmt.name, stmt.head.is_temporary())?;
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
            head: stmt.head,
            query: stmt.query.as_ref(),
            like_path: stmt.like_path.as_ref(),
        })?;
        base.connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
        let (partition_by, cluster_by) = (stmt.partition_by.as_ref(), stmt.cluster_by.as_ref());
        let (partition_by_list, cluster_by_list) = if partition_by.is_some() || cluster_by.is_some()
        {
            let scope = self.layout_scope_of(&mut base, &[], query.is_some());
            self.resolve_partition_and_cluster(partition_by, cluster_by, &scope)?
        } else {
            Default::default()
        };
        let source = match (query, source) {
            (Some(query), _) => {
                self.defer_value_table_error("TABLE", query.is_value_table);
                Some(r::CreateTableSource::Query(query))
            }
            (None, Some(source)) => {
                if !stmt.head.is_temporary() {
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
                Some(if source.is_copy {
                    r::CreateTableSource::Copy(scan)
                } else {
                    r::CreateTableSource::Clone(scan)
                })
            }
            (None, None) if base.like_table.is_none() && base.column_definition_list.is_empty() => {
                reject!(stmt.span, "No column definitions in CREATE TABLE");
            }
            (None, None) => None,
        };
        Ok(r::Statement::CreateTable(r::CreateTableStmt {
            base,
            partition_by_list,
            cluster_by_list,
            source,
        }))
    }

    pub(crate) fn resolve_create_external_table(
        &mut self,
        stmt: &ast::CreateExternalTableStatement,
    ) -> Result<r::Statement> {
        if stmt.head.is_temporary() {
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
            head: stmt.head,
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
        let create_mode = create_mode(stmt.span, stmt.head, "CREATE SNAPSHOT TABLE")?;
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
    ) -> Result<(r::CreateTableBase, Option<r::QueryStmt>)> {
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
            let columns = column_definition_list.iter();
            let columns = Vec::from_iter(columns.map(|column| (&*column.name, &column.ty)));
            primary_key = self.resolve_primary_key(elements, &columns)?;
            foreign_key_list = self.resolve_foreign_keys(elements, &columns)?;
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

        let create_mode = create_mode(ast.span, ast.head, ast.statement)?;
        let is_temp = is_temp(ast.span, ast.head, ast.statement)?;
        let option_list = self.resolve_options_list(ast.options, ast.option_target)?;
        if is_temp && !option_list.is_empty() {
            reject!("OPTIONS on temporary tables are not supported");
        }

        let query = match ast.query {
            None => None,
            Some(query) if column_definition_list.is_empty() => {
                let producer = QueryProducer::Named(CREATE_AS_PRODUCER);
                let query = self.resolve_stored_query(query, "TABLE", producer, true)?;
                column_definition_list = self.columns_of_stored_query(&query, &table_name);
                Some(query)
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

        refuse(
            table_constraints(elements).find_map(|constraint| match constraint {
                ast::TableConstraint::Check(check) => Some(check),
                _ => None,
            }),
        )?;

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

    /// The names that the clauses for the layout of the new `table` see. Unless it stores the
    /// result of a query, these get its pseudo-columns too.
    pub(crate) fn layout_scope_of(
        &mut self,
        table: &mut r::CreateTableBase,
        columns_in_paths: &[r::ColumnDefinition],
        has_query: bool,
    ) -> Scope {
        if !has_query {
            let producer = to_path_literal(&table.name_path);
            table.pseudo_column_list = PSEUDO_COLUMNS
                .into_iter()
                .map(|(name, ty)| self.new_column(&producer, name, ty))
                .collect();
        }
        let columns = table.column_definition_list.iter().chain(columns_in_paths);
        layout_scope(columns, &table.pseudo_column_list)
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
    is_temporary: bool,
) -> Result<()> {
    let message = if is_empty_path(name) {
        format!("Invalid {object} name \"{name}\"")
    } else if is_temporary && !is_temporary_table_path(name) {
        format!("Temporary {object}s may not be qualified")
    } else if !is_temporary && is_session_path(name) {
        SESSION_NOT_ALLOWED.to_owned()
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
    pub(crate) head: ast::CreateHead,
    pub(crate) query: Option<&'a ast::Query>,
    pub(crate) like_path: Option<&'a ast::PathExpression>,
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
