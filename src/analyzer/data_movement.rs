use super::Analyzer;
use super::ddl::{CreateTableClauses, StorageClauses, identifier_vector};
use super::hint_or_option::{option_entries, reject_unpositioned_option_names};
use super::output_columns;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::{OptionTarget, lookup, set_before_analysis};
use crate::bigquery::export_service::format_of_service;
use crate::bigquery::file_options::FileOptions;
use crate::bigquery::file_uri::{load_data_error, load_data_path_error};
use crate::bigquery::option_setting::{OptionValues, unevaluated_option};
use crate::bigquery::tables_before_analysis::TableLookup;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use std::borrow::Cow;

const EXPORT_DATA_PRODUCER: &str = "$export_data";

/// Checks the last `uri` that `EXPORT DATA` sets, and that its storage `has_connection`.
fn check_export_uri(uri: &r::Value, has_connection: bool) -> Result<()> {
    let uri = match uri {
        r::Value::String(uri) => uri,
        _ => "",
    };
    let of_another_cloud = uri.starts_with("s3://") || uri.starts_with("azure://");
    if of_another_cloud || format_of_service(uri).is_some() {
        return Ok(());
    }
    if has_connection {
        reject!("EXPORT DATA doesn't support using a Connection for the current storage");
    }
    if uri.is_empty() {
        reject!("Option 'uri' is missing or empty.");
    }
    if !uri.starts_with("gs://") {
        reject!("uri must start with a valid prefix.");
    }
    Ok(())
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
        let with_connection = stmt.with_connection.as_ref();
        if let Some(uri) = &uri {
            check_export_uri(uri, with_connection.is_some())?;
        }
        self.look_up_connection(with_connection)?;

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
            connection: self.resolve_with_connection_clause(with_connection)?,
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
        let mut options = OptionValues::default();
        let from_files_option_list =
            self.resolve_options_list(Some(from_files), OptionTarget::LoadDataFromFiles)?;
        for option in &from_files_option_list {
            let value = self.evaluated_option(&option.name, &option.value)?;
            let declared = lookup(OptionTarget::LoadDataFromFiles, &option.name)
                .expect("the names are those of declared options");
            options.push(declared.name, value.map(Cow::Owned));
        }
        let files = FileOptions {
            options,
            is_loaded: true,
        };
        if stmt.is_temp && !self.analyze_options.in_script_or_session {
            reject!("Use of LOAD DATA statement with TEMP TABLE requires a script or session");
        }
        let uris = files.uris();
        if let Some(error) = uris.iter().find_map(|uri| load_data_path_error(uri)) {
            reject!("{error}");
        }
        files
            .check(
                stmt.elements.is_some(),
                stmt.with_partition_columns.is_some(),
                self.analyze_options.time_zone_offsets.as_deref(),
                self.catalog,
            )
            .map_err(|error| {
                if files.options.all_are_known() {
                    error
                } else {
                    unevaluated_option()
                }
            })?;
        if let Some(error) = load_data_error(&uris, stmt.with_connection.is_some()) {
            reject!("{error}");
        }
        if stmt.partitions.is_some() && stmt.insertion_mode == ast::LoadInsertionMode::Overwrite {
            reject!(
                stmt.span,
                "PARTITIONS clause cannot be used with LOAD DATA OVERWRITE. Please use LOAD DATA \
                 INTO <table> [OVERWRITE] PARTITIONS instead."
            );
        }

        let (mut base, _) = self.resolve_create_table_base(&CreateTableClauses {
            statement: "LOAD DATA",
            option_target: OptionTarget::LoadDataTable,
            column_option_target: OptionTarget::LoadDataColumn,
            span: stmt.span,
            name: &stmt.name,
            elements: stmt.elements.as_ref(),
            options: stmt.options.as_ref(),
            collate: stmt.collate.as_ref(),
            scope: if stmt.is_temp {
                ast::CreateScope::Temporary
            } else {
                ast::CreateScope::Default
            },
            is_or_replace: false,
            is_if_not_exists: false,
            query: None,
            like_path: None,
        })?;
        let with_partition_columns = self.resolve_with_partition_columns(
            stmt.with_partition_columns.as_ref(),
            &stmt.name,
            "LOAD DATA",
            &base.column_definition_list,
        )?;
        let storage = self
            .resolve_table_storage(
                &mut base,
                &StorageClauses {
                    with_connection: stmt.with_connection.as_ref(),
                    partition_columns: with_partition_columns.as_ref(),
                    partitions: stmt.partitions.as_ref(),
                    partition_by: stmt.partition_by.as_ref(),
                    cluster_by: stmt.cluster_by.as_ref(),
                },
                false,
            )
            .map_err(|error| match error.analysis_kind() {
                Some(AnalysisKind::NameNotFound) if stmt.elements.is_none() => Error::unsupported(
                    "LOAD DATA that partitions or clusters by a column of the files, without a \
                     list of the columns",
                ),
                _ => error,
            })?;

        Ok(r::Statement::LoadData(r::LoadDataStmt {
            insertion_mode: stmt.insertion_mode,
            base,
            partitions: storage.partitions,
            partition_by_list: storage.partition_by_list,
            cluster_by_list: storage.cluster_by_list,
            with_partition_columns,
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
