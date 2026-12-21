use super::clone_or_copy::{CloneOrCopySource, reject_conflicting_sources};
use super::columns::{column_definitions, resolve_default_collation, table_constraints};
use super::keys::ColumnIndex;
use super::query_output::{CREATE_AS_PRODUCER, DeclaredColumns, QueryOutput, QueryProducer};
use super::{create_mode, create_scope, identifier_vector};
use crate::analyzer::Analyzer;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::bigquery::CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::temporary_table::{
    SESSION_IS_NOT_ALLOWED_HERE, TEMPORARY_TABLE_OPTIONS_ARE_NOT_SUPPORTED,
    names_its_temporary_table, names_nothing, places_a_table_in_the_session_dataset,
};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, CollationName};
use std::sync::Arc;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_table(
        &mut self,
        stmt: &ast::CreateTableStatement,
    ) -> Result<r::Statement> {
        self.reject_created_name("table", &stmt.name, stmt.scope)?;
        if stmt.scope != ast::CreateScope::Temporary
            && places_a_table_in_the_session_dataset(&stmt.name)
        {
            return Err(Error::invalid_clause(
                Some(stmt.name.span),
                SESSION_IS_NOT_ALLOWED_HERE,
            ));
        }
        let source = CloneOrCopySource::of(stmt);
        let snapshot = match source {
            Some(source) => self.source_snapshot(source)?,
            None => None,
        };
        reject_conflicting_sources(stmt)?;
        let CreateTableParts {
            base,
            partition_by_list,
            cluster_by_list,
            query,
            ..
        } = self.resolve_create_table_base(CreateTableClauses {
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
            partition_by: stmt.partition_by.as_ref(),
            cluster_by: stmt.cluster_by.as_ref(),
            with_partition_columns: None,
            with_connection: stmt.with_connection.as_ref(),
            scope: stmt.scope,
            is_or_replace: stmt.is_or_replace,
            is_if_not_exists: stmt.is_if_not_exists,
            query: stmt.query.as_ref(),
            like_path: stmt.like_path.as_ref(),
        })?;

        match query {
            Some(QueryOutput {
                scan,
                output_column_list,
                is_value_table,
            }) => {
                self.note_ddl_value_table("TABLE", is_value_table);
                Ok(r::Statement::CreateTableAsSelect(
                    r::CreateTableAsSelectStmt {
                        hint_list: Vec::new(),
                        base: r::CreateTableBase {
                            is_value_table,
                            ..base
                        },
                        partition_by_list,
                        cluster_by_list,
                        output_column_list,
                        query: scan,
                    },
                ))
            }
            None => {
                let scan = match source {
                    Some(source) => {
                        if stmt.scope != ast::CreateScope::Temporary {
                            self.report_lookup_failure(&stmt.name)?;
                        }
                        if !base.column_definition_list.is_empty() {
                            return Err(Error::invalid_clause(
                                stmt.elements.as_ref().map(|list| list.span),
                                format!(
                                    "CREATE TABLE {} cannot define column list",
                                    source.keyword
                                ),
                            ));
                        }
                        Some(Box::new(
                            self.resolve_clone_or_copy_source(source, snapshot)?,
                        ))
                    }
                    None if base.like_table.is_none() && base.column_definition_list.is_empty() => {
                        return Err(Error::invalid_clause(
                            Some(stmt.span),
                            "No column definitions in CREATE TABLE",
                        ));
                    }
                    None => None,
                };
                let (clone_from, copy_from) = match stmt.clone_from {
                    Some(_) => (scan, None),
                    None => (None, scan),
                };
                Ok(r::Statement::CreateTable(r::CreateTableStmt {
                    hint_list: Vec::new(),
                    base,
                    clone_from,
                    copy_from,
                    partition_by_list,
                    cluster_by_list,
                }))
            }
        }
    }

    pub(in crate::analyzer) fn resolve_create_external_table(
        &mut self,
        stmt: &ast::CreateExternalTableStatement,
    ) -> Result<r::Statement> {
        if stmt.scope == ast::CreateScope::Temporary {
            return Err(Error::product_restriction(
                Some(stmt.span),
                CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED,
            ));
        }
        if let Some(like) = &stmt.like_path {
            return Err(Error::feature_not_enabled(
                Some(like.span),
                "CREATE EXTERNAL TABLE LIKE is not supported",
            ));
        }
        let CreateTableParts {
            base,
            with_partition_columns,
            ..
        } = self.resolve_create_table_base(CreateTableClauses {
            statement: "CREATE EXTERNAL TABLE",
            option_target: OptionTarget::ExternalTable,
            column_option_target: OptionTarget::ExternalTableColumn,
            span: stmt.span,
            name: &stmt.name,
            elements: stmt.elements.as_ref(),
            options: Some(&stmt.options),
            collate: stmt.collate.as_ref(),
            partition_by: None,
            cluster_by: None,
            with_partition_columns: stmt.with_partition_columns.as_ref(),
            with_connection: stmt.with_connection.as_ref(),
            scope: stmt.scope,
            is_or_replace: stmt.is_or_replace,
            is_if_not_exists: stmt.is_if_not_exists,
            query: None,
            like_path: None,
        })?;
        Ok(r::Statement::CreateExternalTable(
            r::CreateExternalTableStmt {
                hint_list: Vec::new(),
                base,
                with_partition_columns,
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_create_snapshot_table(
        &mut self,
        stmt: &ast::CreateSnapshotTableStatement,
    ) -> Result<r::Statement> {
        if stmt.is_or_replace {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "OR REPLACE is not allowed with CREATE SNAPSHOT TABLE.",
            ));
        }
        let source = CloneOrCopySource::from(&stmt.clone_from);
        let snapshot = self.source_snapshot(source)?;
        self.report_lookup_failure(&stmt.name)?;
        let clone_from = self.resolve_clone_or_copy_source(source, snapshot)?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionTarget::SnapshotTable))?;
        Ok(r::Statement::CreateSnapshotTable(
            r::CreateSnapshotTableStmt {
                hint_list: Vec::new(),
                name_path: identifier_vector(&stmt.name),
                create_scope: r::CreateScope::CreateDefaultScope,
                create_mode: if stmt.is_if_not_exists {
                    r::CreateMode::CreateIfNotExists
                } else {
                    r::CreateMode::CreateDefault
                },
                clone_from,
                option_list,
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_create_table_base(
        &mut self,
        ast: CreateTableClauses<'_>,
    ) -> Result<CreateTableParts> {
        let table_name = ast.name.to_sql();
        let default_collation = ast
            .collate
            .map(resolve_default_collation)
            .transpose()?
            .unwrap_or_default();

        let elements = ast.elements.map_or(&[][..], |list| &list.elements);
        let columns = column_definitions(elements);

        let mut column_definition_list = Vec::new();
        let mut primary_key = None;
        let mut foreign_key_list = Vec::new();
        if !columns.is_empty() {
            if let Some(like) = ast.like_path {
                return Err(Error::invalid_clause(
                    Some(like.span),
                    "Cannot have both column definition list and LIKE",
                ));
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
            return Err(Error::invalid_clause(
                Some(ast.span),
                format!(
                    "{word} definition is only allowed with explicit column definitions in {}",
                    ast.statement,
                ),
            ));
        }

        let like_table = match ast.like_path {
            None => None,
            Some(path) => {
                let table = self.find_table(path)?;
                column_definition_list = self.column_definitions_of(&table, &table_name);
                Some(r::LikeTable {
                    table,
                    written_path: path.written_path(),
                })
            }
        };

        let create_mode = create_mode(
            ast.span,
            ast.is_or_replace,
            ast.is_if_not_exists,
            ast.statement,
        )?;
        let create_scope = create_scope(ast.span, ast.scope, ast.statement)?;
        let option_list = self.resolve_options_list(ast.options, Some(ast.option_target))?;
        if create_scope == r::CreateScope::CreateTemp && !option_list.is_empty() {
            return Err(Error::product_restriction(
                None,
                TEMPORARY_TABLE_OPTIONS_ARE_NOT_SUPPORTED,
            ));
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
            return Err(Error::feature_not_enabled(
                Some(check.span),
                "CHECK constraints are not supported",
            ));
        }

        let with_partition_columns = ast
            .with_partition_columns
            .map(|clause| {
                self.resolve_with_partition_columns(
                    clause,
                    &table_name,
                    &ast,
                    &column_definition_list,
                )
            })
            .transpose()?;

        let connection = self.resolve_with_connection_clause(ast.with_connection)?;

        let mut pseudo_column_list = Vec::new();
        if query.is_none() && (ast.partition_by.is_some() || ast.cluster_by.is_some()) {
            let producer: Arc<str> = table_name.as_str().into();
            for declared in crate::service::resource::DdlPseudoColumn::ALL {
                pseudo_column_list.push(self.new_column(
                    Arc::clone(&producer),
                    declared.name().to_lower(),
                    declared.ty(),
                ));
            }
        }

        let (partition_by_list, cluster_by_list) = self.resolve_partition_and_cluster(
            ast.partition_by,
            ast.cluster_by,
            &column_definition_list,
            &pseudo_column_list,
        )?;
        Ok(CreateTableParts {
            base: r::CreateTableBase {
                name_path: identifier_vector(ast.name),
                create_scope,
                create_mode,
                option_list,
                column_definition_list,
                pseudo_column_list,
                primary_key,
                foreign_key_list,
                is_value_table: false,
                collation_name: default_collation,
                connection,
                like_table,
            },
            partition_by_list,
            cluster_by_list,
            query,
            with_partition_columns,
        })
    }

    fn column_definitions_of(
        &mut self,
        table: &Arc<dyn crate::catalog::Table>,
        table_name: &str,
    ) -> Vec<r::ColumnDefinition> {
        let producer: Arc<str> = table_name.into();
        table
            .columns()
            .iter()
            .map(|column| {
                let resolved = self.new_column_with_collation(
                    Arc::clone(&producer),
                    column.name(),
                    column.ty().clone(),
                    column.collation().clone(),
                );
                r::ColumnDefinition {
                    name: column.name().to_owned(),
                    ty: column.ty().clone(),
                    annotations: annotations_of_copied_collation(&resolved.collation),
                    column: resolved,
                    default_value: None,
                }
            })
            .collect()
    }

    fn resolve_with_partition_columns(
        &mut self,
        clause: &ast::WithPartitionColumnsClause,
        table_name: &str,
        ast: &CreateTableClauses<'_>,
        already_defined: &[r::ColumnDefinition],
    ) -> Result<r::WithPartitionColumns> {
        let elements = clause
            .elements
            .as_ref()
            .map_or(&[][..], |list| &list.elements);
        for element in elements {
            match element {
                ast::TableElement::Constraint(constraint) => {
                    return Err(Error::feature_not_enabled(
                        Some(constraint.span()),
                        format!("{} is unsupported", constraint.node_name()),
                    ));
                }
                ast::TableElement::Column(column) => {
                    if let Some(attributes) = &column.schema.attributes
                        && !attributes.attributes.is_empty()
                    {
                        return Err(Error::feature_not_enabled(
                            Some(column.span),
                            "column attributes are unsupported for columns in WITH PARTITION \
                             COLUMNS clause",
                        ));
                    }
                    if let Some(options) = &column.schema.options
                        && !options.entries.is_empty()
                    {
                        return Err(Error::feature_not_enabled(
                            Some(column.span),
                            "column options are unsupported for columns in WITH PARTITION COLUMNS \
                             clause",
                        ));
                    }
                }
            }
        }
        Ok(r::WithPartitionColumns {
            column_definition_list: self.resolve_column_definitions(
                &column_definitions(elements),
                table_name,
                ast.statement,
                ast.column_option_target,
                already_defined,
            )?,
        })
    }

    /// Rejects the name of a created `object`, a table or model, ahead of the rest of its
    /// statement, as BigQuery does.
    pub(super) fn reject_created_name(
        &self,
        object: &str,
        name: &ast::PathExpression,
        scope: ast::CreateScope,
    ) -> Result<()> {
        reject_malformed_created_name(object, name, scope)?;
        if scope == ast::CreateScope::Temporary
            && self.analyze_options.temporary_table_holder() == crate::TemporaryTableHolder::None
        {
            return Err(Error::product_restriction(
                None,
                format!(
                    "Use of CREATE TEMPORARY {} requires a script or session",
                    object.to_upper()
                ),
            ));
        }
        Ok(())
    }
}

pub(in crate::analyzer) fn reject_malformed_created_name(
    object: &str,
    name: &ast::PathExpression,
    scope: ast::CreateScope,
) -> Result<()> {
    let message = if names_nothing(name) {
        format!("Invalid {object} name \"{}\"", name.written_path())
    } else if scope == ast::CreateScope::Temporary && !names_its_temporary_table(name) {
        format!("Temporary {object}s may not be qualified")
    } else {
        return Ok(());
    };
    Err(Error::invalid_clause(Some(name.span), message))
}

fn annotations_of_copied_collation(collation: &Collation) -> Option<r::ColumnAnnotations> {
    let name = collation.scalar_name()?;
    Some(r::ColumnAnnotations {
        collation_name: CollationName::written(name),
        ..r::ColumnAnnotations::default()
    })
}

/// The clauses `CREATE TABLE`, `CREATE EXTERNAL TABLE` and `LOAD DATA` share.
pub(in crate::analyzer) struct CreateTableClauses<'a> {
    pub(in crate::analyzer) statement: &'static str,
    pub(in crate::analyzer) option_target: OptionTarget,
    pub(in crate::analyzer) column_option_target: OptionTarget,
    pub(in crate::analyzer) span: Span,
    pub(in crate::analyzer) name: &'a ast::PathExpression,
    pub(in crate::analyzer) elements: Option<&'a ast::TableElementList>,
    pub(in crate::analyzer) options: Option<&'a ast::OptionsList>,
    pub(in crate::analyzer) collate: Option<&'a ast::Collate>,
    pub(in crate::analyzer) partition_by: Option<&'a ast::PartitionBy>,
    pub(in crate::analyzer) cluster_by: Option<&'a ast::ClusterBy>,
    pub(in crate::analyzer) with_partition_columns: Option<&'a ast::WithPartitionColumnsClause>,
    pub(in crate::analyzer) with_connection: Option<&'a ast::WithConnectionClause>,
    pub(in crate::analyzer) scope: ast::CreateScope,
    pub(in crate::analyzer) is_or_replace: bool,
    pub(in crate::analyzer) is_if_not_exists: bool,
    pub(in crate::analyzer) query: Option<&'a ast::Query>,
    pub(in crate::analyzer) like_path: Option<&'a ast::PathExpression>,
}

pub(in crate::analyzer) struct CreateTableParts {
    pub(in crate::analyzer) base: r::CreateTableBase,
    pub(in crate::analyzer) partition_by_list: Vec<r::Expr>,
    pub(in crate::analyzer) cluster_by_list: Vec<r::Expr>,
    pub(in crate::analyzer) query: Option<QueryOutput>,
    pub(in crate::analyzer) with_partition_columns: Option<r::WithPartitionColumns>,
}

/// The first kind of key among the constraints of a statement that defines no columns.
fn constraint_without_columns(elements: &[ast::TableElement]) -> Option<&'static str> {
    let mut constraints = table_constraints(elements);
    if constraints
        .clone()
        .any(|constraint| matches!(constraint, ast::TableConstraint::PrimaryKey(_)))
    {
        Some("Primary key")
    } else {
        constraints
            .any(|constraint| matches!(constraint, ast::TableConstraint::ForeignKey(_)))
            .then_some("Foreign key")
    }
}
