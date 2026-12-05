use super::columns::{resolve_default_collation, written_columns};
use super::derived_source::{
    DerivedFrom, reject_a_column_list_beside, reject_conflicting_derived_sources,
};
use super::keys::ColumnIndex;
use super::query_output::{
    AdaptSite, CREATE_AS_PRODUCER, ColumnDefinitionList, QueryOutput, QueryProducer,
};
use super::{create_modifiers, create_statement_options, identifier_vector};
use crate::analyzer::{Analyzer, WrittenStatement};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED;
use crate::product::ddl_option::OptionSite;
use crate::product::temporary_table::{
    CREATE_TEMPORARY_TABLE_NEEDS_A_SCRIPT_OR_SESSION, SESSION_IS_NOT_ALLOWED_HERE,
    TEMPORARY_TABLE_OPTIONS_ARE_NOT_SUPPORTED, TEMPORARY_TABLES_MAY_NOT_BE_QUALIFIED,
    names_its_temporary_table, names_nothing, places_a_table_in_the_session_dataset,
};
use crate::resolved as r;
use crate::types::{Collation, CollationName};
use std::sync::Arc;

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_create_table(
        &mut self,
        stmt: &ast::CreateTableStatement,
    ) -> Result<r::Statement> {
        let written = if stmt.query.is_some() {
            WrittenStatement::CreateTableAsSelect
        } else {
            WrittenStatement::CreateTable
        };
        self.a_created_table_name_the_request_cannot_hold(stmt)?;

        let derived_snapshot = self.a_derived_source_snapshot_bigquery_evaluates_first(stmt)?;
        reject_conflicting_derived_sources(stmt)?;
        let CreateTableParts {
            base,
            partition_by_list,
            cluster_by_list,
            query,
            with_partition_columns,
        } = self.resolve_create_table_base(
            CreateTableAst {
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
            },
            written,
        )?;
        assert!(
            with_partition_columns.is_none(),
            "the grammar has no WITH PARTITION COLUMNS after CREATE TABLE, so none was passed in",
        );

        match query {
            Some(QueryOutput {
                scan,
                output_column_list,
                is_value_table,
            }) => {
                self.note_a_ddl_value_table("TABLE", is_value_table);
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
                let mut clone_from = None;
                let mut copy_from = None;
                if (stmt.clone_from.is_some() || stmt.copy_from.is_some())
                    && stmt.scope != ast::CreateScope::Temporary
                {
                    self.a_target_name_the_catalog_refuses(&stmt.name)?;
                }
                if let Some(source) = &stmt.clone_from {
                    reject_a_column_list_beside(DerivedFrom::Clone, stmt, &base)?;
                    self.note_a_partition_filtered_source(
                        DerivedFrom::Clone,
                        source.where_clause.as_ref(),
                    );
                    clone_from = Some(Box::new(self.resolve_clone_or_copy_source(
                        &source.path,
                        source.for_system_time.as_ref().zip(derived_snapshot),
                        source.where_clause.as_ref(),
                    )?));
                } else if let Some(source) = &stmt.copy_from {
                    reject_a_column_list_beside(DerivedFrom::Copy, stmt, &base)?;
                    self.note_a_partition_filtered_source(
                        DerivedFrom::Copy,
                        source.where_clause.as_ref(),
                    );
                    copy_from = Some(Box::new(self.resolve_clone_or_copy_source(
                        &source.path,
                        source.for_system_time.as_ref().zip(derived_snapshot),
                        source.where_clause.as_ref(),
                    )?));
                } else if base.like_table.is_none() && base.column_definition_list.is_empty() {
                    return Err(Error::invalid_clause(
                        Some(stmt.span),
                        format!("No column definitions in {}", written.name()),
                    ));
                }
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
        let written = WrittenStatement::CreateExternalTable;
        if stmt.scope == ast::CreateScope::Temporary {
            return Err(Error::product_restriction(
                Some(stmt.span),
                CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED,
            ));
        }
        if let Some(like) = &stmt.like_path {
            return Err(Error::feature_not_enabled(
                Some(like.span),
                format!("{} LIKE is not supported", written.name()),
            ));
        }
        let CreateTableParts {
            base,
            partition_by_list,
            cluster_by_list,
            query,
            with_partition_columns,
        } = self.resolve_create_table_base(
            CreateTableAst {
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
            },
            written,
        )?;
        assert!(
            query.is_none() && partition_by_list.is_empty() && cluster_by_list.is_empty(),
            "the grammar has no AS query, PARTITION BY or CLUSTER BY after CREATE EXTERNAL \
             TABLE, so nothing can have resolved into one",
        );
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
        let written = WrittenStatement::CreateSnapshotTable;
        if stmt.is_or_replace {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                format!("OR REPLACE is not allowed with {}.", written.name()),
            ));
        }
        let source = &stmt.clone_from;
        let snapshot = self.a_source_snapshot_bigquery_evaluates_first(
            &source.path,
            source.for_system_time.as_ref(),
        )?;
        self.a_target_name_the_catalog_refuses(&stmt.name)?;
        self.note_a_partition_filtered_source(DerivedFrom::Clone, source.where_clause.as_ref());
        let clone_from = self.resolve_clone_or_copy_source(
            &source.path,
            source.for_system_time.as_ref().zip(snapshot),
            source.where_clause.as_ref(),
        )?;
        let (create_scope, create_mode) = create_statement_options(
            create_modifiers!(stmt, ast::CreateScope::Default),
            written.name(),
        )?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionSite::SnapshotTable))?;
        Ok(r::Statement::CreateSnapshotTable(
            r::CreateSnapshotTableStmt {
                hint_list: Vec::new(),
                name_path: identifier_vector(&stmt.name),
                create_scope,
                create_mode,
                clone_from,
                option_list,
            },
        ))
    }

    pub(in crate::analyzer) fn resolve_create_table_base(
        &mut self,
        ast: CreateTableAst<'_>,
        written: WrittenStatement,
    ) -> Result<CreateTableParts> {
        let table_name = ast.name.to_sql();
        let default_collation = ast
            .collate
            .map(resolve_default_collation)
            .transpose()?
            .unwrap_or_default();

        let elements: &[ast::TableElement] = match ast.elements {
            Some(list) => &list.elements,
            None => &[],
        };
        let columns = written_columns(elements);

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
            column_definition_list =
                self.resolve_column_definitions(&columns, &table_name, written, &[])?;
            let index = ColumnIndex::of_definitions(&column_definition_list);
            primary_key = self.resolve_primary_key(elements, &index)?;
            foreign_key_list = self.resolve_foreign_keys(elements, &index)?;
        } else if (ast.query.is_some() || written.allows_external_source())
            && let Some(word) = constraint_without_columns(elements)
        {
            return Err(Error::invalid_clause(
                Some(ast.span),
                format!(
                    "{word} definition is only allowed with explicit column definitions in {}",
                    written.name(),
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

        let (create_scope, create_mode) =
            create_statement_options(create_modifiers!(ast), written.name())?;
        let option_list =
            self.resolve_options_list(ast.options, Some(written.table_option_site()))?;
        if create_scope == r::CreateScope::CreateTemp && !option_list.is_empty() {
            return Err(Error::product_restriction(
                None,
                TEMPORARY_TABLE_OPTIONS_ARE_NOT_SUPPORTED,
            ));
        }

        let query = ast
            .query
            .map(|query| {
                if column_definition_list.is_empty() {
                    let (out, defs) = self.resolve_query_and_output_columns(
                        query,
                        "TABLE",
                        QueryProducer::Named(CREATE_AS_PRODUCER),
                        &table_name,
                        None,
                        ColumnDefinitionList::Wanted,
                    )?;
                    column_definition_list = defs;
                    Ok(out)
                } else {
                    let site = match ast.like_path {
                        Some(path) => AdaptSite::LikeTable(path),
                        None => AdaptSite::WrittenColumns {
                            columns: &columns,
                            elements_span: ast.elements.map_or(ast.span, |list| list.span),
                        },
                    };
                    self.resolve_and_adapt_query(query, &column_definition_list, site)
                }
            })
            .transpose()?;

        if let Some(check) = elements.iter().find_map(|e| match e {
            ast::TableElement::Constraint(c) => match &**c {
                ast::TableConstraint::Check(check) => Some(check),
                _ => None,
            },
            ast::TableElement::Column(_) => None,
        }) {
            return Err(Error::feature_not_enabled(
                Some(check.span),
                "CHECK constraints are not supported",
            ));
        }

        let with_partition_columns = match ast.with_partition_columns {
            None => None,
            Some(clause) => {
                assert!(
                    written.allows_external_source(),
                    "upstream gates WITH PARTITION COLUMNS on AllowsExternalSource as well as on \
                     the feature, because it shares these base properties with AUX LOAD DATA; \
                     here the clause reaches this function from CREATE EXTERNAL TABLE alone",
                );
                Some(self.resolve_with_partition_columns(
                    clause,
                    &table_name,
                    written,
                    &column_definition_list,
                )?)
            }
        };

        let connection = self.resolve_with_connection_clause(ast.with_connection)?;

        let a_partitioning_clause_of_a_table_that_writes_its_own_schema =
            query.is_none() && (ast.partition_by.is_some() || ast.cluster_by.is_some());
        let mut pseudo_column_list = Vec::new();
        if a_partitioning_clause_of_a_table_that_writes_its_own_schema {
            let producer: Arc<str> = table_name.as_str().into();
            for declared in crate::service::resource::DdlPseudoColumn::ALL {
                pseudo_column_list.push(self.new_column(
                    Arc::clone(&producer),
                    declared.name().to_ascii_lowercase(),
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
                    annotations: annotations_of_a_copied_collation(&resolved.collation),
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
        written: WrittenStatement,
        already_defined: &[r::ColumnDefinition],
    ) -> Result<r::WithPartitionColumns> {
        let elements: &[ast::TableElement] = match &clause.elements {
            Some(list) => &list.elements,
            None => &[],
        };
        let mut columns: Vec<&ast::ColumnDefinition> = Vec::with_capacity(elements.len());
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
                    columns.push(column);
                }
            }
        }
        Ok(r::WithPartitionColumns {
            column_definition_list: self.resolve_column_definitions(
                &columns,
                table_name,
                written,
                already_defined,
            )?,
        })
    }

    fn a_created_table_name_the_request_cannot_hold(
        &self,
        stmt: &ast::CreateTableStatement,
    ) -> Result<()> {
        a_malformed_created_table_name(stmt)?;
        if stmt.scope != ast::CreateScope::Temporary {
            if places_a_table_in_the_session_dataset(&stmt.name) {
                return Err(Error::invalid_clause(
                    Some(stmt.name.span),
                    SESSION_IS_NOT_ALLOWED_HERE,
                ));
            }
            return Ok(());
        }
        match self.analyze_options.temporary_table_holder() {
            crate::service::session::TemporaryTableHolder::ScriptOrSession => Ok(()),
            crate::service::session::TemporaryTableHolder::NoneForALoneStatement => Err(
                Error::product_restriction(None, CREATE_TEMPORARY_TABLE_NEEDS_A_SCRIPT_OR_SESSION),
            ),
        }
    }
}

pub(in crate::analyzer) fn a_malformed_created_table_name(
    stmt: &ast::CreateTableStatement,
) -> Result<()> {
    if names_nothing(&stmt.name) {
        return Err(Error::invalid_clause(
            Some(stmt.name.span),
            format!("Invalid table name \"{}\"", stmt.name.written_path()),
        ));
    }
    if stmt.scope == ast::CreateScope::Temporary && !names_its_temporary_table(&stmt.name) {
        return Err(Error::invalid_clause(
            Some(stmt.name.span),
            TEMPORARY_TABLES_MAY_NOT_BE_QUALIFIED,
        ));
    }
    Ok(())
}

fn annotations_of_a_copied_collation(collation: &Collation) -> Option<r::ColumnAnnotations> {
    let name = collation.scalar_name()?;
    Some(r::ColumnAnnotations {
        collation_name: CollationName::written(name),
        ..r::ColumnAnnotations::default()
    })
}

pub(in crate::analyzer) struct CreateTableAst<'a> {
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

fn constraint_without_columns(elements: &[ast::TableElement]) -> Option<&'static str> {
    let has = |want: fn(&ast::TableConstraint) -> bool| {
        elements.iter().any(|e| match e {
            ast::TableElement::Constraint(c) => want(c),
            ast::TableElement::Column(_) => false,
        })
    };
    if has(|c| matches!(c, ast::TableConstraint::PrimaryKey(_))) {
        Some("Primary key")
    } else if has(|c| matches!(c, ast::TableConstraint::ForeignKey(_))) {
        Some("Foreign key")
    } else {
        None
    }
}
