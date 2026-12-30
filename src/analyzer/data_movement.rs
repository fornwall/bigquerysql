use super::Analyzer;
use super::ddl::{CreateTableClauses, CreateTableParts, identifier_vector};
use super::hint_or_option::{option_entries, reject_unpositioned_option_names};
use super::output_columns;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::{OptionTarget, set_before_analysis};
use crate::bigquery::file_options::FileOptions;
use crate::bigquery::file_uri::{load_data_error, load_data_path_error};
use crate::bigquery::tables_before_analysis::TableLookup;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;

const EXPORT_DATA_PRODUCER: &str = "$export_data";

/// Checks the last `uri` that `EXPORT DATA` sets.
fn check_export_uri(uri: &r::Value) -> Result<()> {
    let uri = match uri {
        r::Value::String(uri) => uri,
        _ => "",
    };
    let is_storage = |prefix: &str| uri.starts_with(prefix);
    let is_service = || uri.starts_with("https://") && uri.contains(".googleapis.com/");
    let message = if uri.is_empty() {
        "Option 'uri' is missing or empty."
    } else if ["gs://", "s3://", "azure://"].into_iter().any(is_storage) || is_service() {
        return Ok(());
    } else {
        "uri must start with a valid prefix."
    };
    Err(invalid!("{message}"))
}

impl Analyzer<'_> {
    pub(super) fn resolve_export_data(
        &mut self,
        stmt: &ast::ExportDataStatement,
    ) -> Result<r::Statement> {
        let entries = option_entries(stmt.options.as_ref());
        let mut uri = Some(r::Value::Null);
        for entry in entries {
            if let Some(option) = set_before_analysis(OptionTarget::ExportData, entry) {
                (_, uri) = self.set_option(entry, &option)?;
            }
        }
        reject_connection(
            stmt.with_connection.as_ref(),
            "EXPORT DATA doesn't support using a Connection for the current storage",
        )?;
        if let Some(uri) = &uri {
            check_export_uri(uri)?;
        }

        let query = stmt
            .query
            .as_ref()
            .expect("`parse_export_data_statement` gives every EXPORT DATA statement a query");
        self.look_up_tables(&TableLookup::of(Node::ExportDataStatement(stmt)))?;
        let (scan, scope) = self.resolve_query(query, EXPORT_DATA_PRODUCER)?;
        let is_value_table = scope.columns.is_value_table();
        let output_column_list = output_columns(&scope.columns);

        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::ExportData)?;

        Ok(r::Statement::ExportData(r::ExportDataStmt {
            option_list,
            output_column_list,
            is_value_table,
            query: scan,
        }))
    }

    pub(super) fn resolve_export_model(
        &mut self,
        stmt: &ast::ExportModelStatement,
    ) -> Result<r::Statement> {
        let entries = option_entries(stmt.options.as_ref());
        reject_unpositioned_option_names(OptionTarget::ExportModel, entries)?;
        reject_connection(
            stmt.with_connection.as_ref(),
            "EXPORT MODEL statement does not support WITH CONNECTION clause.",
        )?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::ExportModel)?;
        self.find_model(&stmt.name)?;
        Ok(r::Statement::ExportModel(r::ExportModelStmt {
            model_name_path: identifier_vector(&stmt.name),
            option_list,
        }))
    }

    pub(super) fn resolve_export_metadata(
        &mut self,
        stmt: &ast::ExportMetadataStatement,
    ) -> Result<r::Statement> {
        reject_connection(
            stmt.with_connection.as_ref(),
            "EXPORT METADATA statement does not support WITH CONNECTION clause.",
        )?;
        self.scan_table(&stmt.name, None)?;
        Err(invalid!(
            "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg"
        ))
    }

    pub(super) fn resolve_load_data(
        &mut self,
        stmt: &ast::AuxLoadDataStatement,
    ) -> Result<r::Statement> {
        let from_files = &stmt.from_files.options;
        reject_unpositioned_option_names(OptionTarget::LoadDataFromFiles, from_files)?;
        let mut files = FileOptions::new(OptionTarget::LoadDataFromFiles);
        let from_files_option_list =
            self.resolve_options_list(Some(from_files), OptionTarget::LoadDataFromFiles)?;
        for option in &from_files_option_list {
            let value = self.evaluated_option(&option.name, &option.value)?;
            files.push(&option.name, value);
        }
        if stmt.is_temp {
            return Err(if self.analyze_options.in_script_or_session {
                Error::unsupported("resolving LOAD DATA INTO TEMP TABLE in a script or session")
            } else {
                invalid!("Use of LOAD DATA statement with TEMP TABLE requires a script or session")
            });
        }
        let uris = files.uris();
        if let Some(error) = uris.iter().find_map(|uri| load_data_path_error(uri)) {
            reject!("{error}");
        }
        files.check(
            stmt.elements.is_some(),
            stmt.with_partition_columns.is_some(),
            self.analyze_options.time_zone_offsets.as_deref(),
            self.catalog,
        )?;
        if let Some(error) = load_data_error(&uris, stmt.with_connection.is_some()) {
            reject!("{error}");
        }
        reject_unsupported_load_data_clause(stmt)?;

        let CreateTableParts {
            base,
            partition_by_list,
            cluster_by_list,
            ..
        } = self
            .resolve_create_table_base(CreateTableClauses {
                statement: "LOAD DATA",
                option_target: OptionTarget::LoadDataTable,
                column_option_target: OptionTarget::LoadDataColumn,
                span: stmt.span,
                name: &stmt.name,
                elements: stmt.elements.as_ref(),
                options: stmt.options.as_ref(),
                collate: stmt.collate.as_ref(),
                partition_by: stmt.partition_by.as_ref(),
                cluster_by: stmt.cluster_by.as_ref(),
                with_partition_columns: None,
                with_connection: stmt.with_connection.as_ref(),
                scope: ast::CreateScope::Default,
                is_or_replace: false,
                is_if_not_exists: false,
                query: None,
                like_path: None,
            })
            .map_err(|error| {
                let names_a_column = error.analysis_kind() == Some(AnalysisKind::NameNotFound)
                    && error.span().is_some_and(|name| {
                        let mut clauses = [
                            stmt.partition_by.as_ref().map(|clause| clause.span),
                            stmt.cluster_by.as_ref().map(|clause| clause.span),
                        ]
                        .into_iter()
                        .flatten();
                        clauses.any(|clause| clause.start <= name.start && name.end <= clause.end)
                    });
                if names_a_column && stmt.elements.is_none() {
                    Error::unsupported(
                        "LOAD DATA that partitions or clusters by a column of the files, without a \
                     list of the columns",
                    )
                } else {
                    error
                }
            })?;

        Ok(r::Statement::LoadData(r::LoadDataStmt {
            insertion_mode: stmt.insertion_mode,
            base,
            partition_by_list,
            cluster_by_list,
            from_files_option_list,
        }))
    }
}

fn reject_connection(
    clause: Option<&ast::WithConnectionClause>,
    message: &'static str,
) -> Result<()> {
    match clause {
        Some(_) => Err(invalid!("{message}")),
        None => Ok(()),
    }
}

fn reject_unsupported_load_data_clause(stmt: &ast::AuxLoadDataStatement) -> Result<()> {
    if let Some(partitions) = &stmt.partitions {
        return Err(Error::unsupported(format!(
            "the {} clause of LOAD DATA (BigQuery accepts it, but whether its filter may name \
             only the destination's columns, as in GoogleSQL, is not known)",
            if partitions.is_overwrite {
                "OVERWRITE PARTITIONS"
            } else {
                "PARTITIONS"
            }
        )));
    }
    if stmt.with_partition_columns.is_some() {
        return Err(Error::unsupported(
            "the WITH PARTITION COLUMNS clause of LOAD DATA (GoogleSQL shares it with CREATE \
             EXTERNAL TABLE, and BigQuery's response to it on a LOAD DATA is not known)",
        ));
    }
    Ok(())
}
