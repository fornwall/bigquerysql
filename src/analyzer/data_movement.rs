use super::Analyzer;
use super::ddl::{CreateTableClauses, CreateTableParts, identifier_vector};
use super::hint_or_option::{option_entries, reject_unpositioned_option_names};
use super::output_columns;
use super::query::QueryRole;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::ddl_option::{OptionTarget, lookup};
use crate::bigquery::file_options::FileOptions;
use crate::bigquery::option_setting::failed_to_set;
use crate::catalog::DdlOptionEvaluation;
use crate::error::{Error, Result};
use crate::resolved as r;

const ICEBERG_TABLE_OPTIONS: [&str; 3] = ["file_format", "storage_uri", "table_format"];

const EXPORT_DATA_PRODUCER: &str = "$export_data";

fn sets_option(entries: &[ast::OptionsEntry], name: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.name.name.eq_ignore_case(name))
}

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
    Err(Error::bigquery_restriction(None, message))
}

impl Analyzer<'_> {
    pub(super) fn resolve_export_data(
        &mut self,
        stmt: &ast::ExportDataStatement,
    ) -> Result<r::Statement> {
        let entries = option_entries(stmt.options.as_ref());
        let mut uri = Some(r::Value::Null);
        for entry in entries
            .iter()
            .filter(|entry| entry.name.name.eq_ignore_case("uri"))
        {
            let option = self.resolve_request_option(entry, OptionTarget::ExportData)?;
            uri = self.value_set("uri", &option.value)?;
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
        let (scan, scope) =
            self.resolve_query(query, EXPORT_DATA_PRODUCER, QueryRole::Statement)?;
        let is_value_table = scope.columns.is_value_table();
        let output_column_list = output_columns(&scope.columns);

        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionTarget::ExportData))?;

        Ok(r::Statement::ExportData(r::ExportDataStmt {
            hint_list: Vec::new(),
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
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionTarget::ExportModel))?;
        self.find_model(&stmt.name)?;
        Ok(r::Statement::ExportModel(r::ExportModelStmt {
            hint_list: Vec::new(),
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
        Err(Error::bigquery_restriction(
            None,
            "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg",
        ))
    }

    pub(super) fn resolve_load_data(
        &mut self,
        stmt: &ast::AuxLoadDataStatement,
    ) -> Result<r::Statement> {
        let from_files = &stmt.from_files.options;
        reject_unpositioned_option_names(OptionTarget::LoadDataFromFiles, from_files)?;
        let mut files = FileOptions::default();
        let mut from_files_option_list = Vec::with_capacity(from_files.len());
        for entry in from_files {
            let option = self.resolve_request_option(entry, OptionTarget::LoadDataFromFiles)?;
            self.push_file_option(&mut files, entry, &option)?;
            from_files_option_list.push(option);
        }
        let options = option_entries(stmt.options.as_ref());
        if ICEBERG_TABLE_OPTIONS
            .iter()
            .any(|name| sets_option(options, name))
        {
            return Err(Error::bigquery_restriction(
                None,
                "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.",
            ));
        }
        if stmt.is_temp {
            return Err(match self.analyze_options.temporary_table_holder {
                crate::TemporaryTableHolder::None => Error::bigquery_restriction(
                    None,
                    "Use of LOAD DATA statement with TEMP TABLE requires a script or session",
                ),
                crate::TemporaryTableHolder::ScriptOrSession => {
                    Error::unsupported("resolving LOAD DATA INTO TEMP TABLE in a script or session")
                }
            });
        }
        files.check(
            stmt.elements.is_some(),
            stmt.with_partition_columns.is_some(),
            self.analyze_options.time_zone_offsets.as_deref(),
        )?;
        reject_unsupported_load_data_clause(stmt)?;

        let CreateTableParts {
            base,
            partition_by_list,
            cluster_by_list,
            ..
        } = self.resolve_create_table_base(CreateTableClauses {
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
        })?;

        Ok(r::Statement::LoadData(r::LoadDataStmt {
            hint_list: Vec::new(),
            insertion_mode: stmt.insertion_mode,
            base,
            partition_by_list,
            cluster_by_list,
            from_files_option_list,
        }))
    }

    fn push_file_option(
        &self,
        files: &mut FileOptions,
        entry: &ast::OptionsEntry,
        option: &r::ResolvedOption,
    ) -> Result<()> {
        let name = lookup(OptionTarget::LoadDataFromFiles, &option.name)
            .expect("a FROM FILES list with an undeclared option is rejected by its names")
            .name;
        files.push(name, self.value_set(name, &option.value)?, entry.name.span)
    }

    /// The value that the option `name` is set to, or `None` if the catalog does not evaluate it.
    fn value_set(&self, name: &str, value: &r::Expr) -> Result<Option<r::Value>> {
        if let r::Expr::Literal { value, .. } = value {
            return Ok(Some(value.clone()));
        }
        match crate::catalog::evaluated_ddl_option(self.catalog, value)? {
            DdlOptionEvaluation::Evaluated(value) => Ok(Some(value)),
            DdlOptionEvaluation::EvaluationError(error) => {
                let message = format!("{error}; {}", failed_to_set(name));
                Err(Error::bigquery_restriction(None, message))
            }
            DdlOptionEvaluation::NotEvaluated => Ok(None),
        }
    }
}

fn reject_connection(
    clause: Option<&ast::WithConnectionClause>,
    message: &'static str,
) -> Result<()> {
    match clause {
        Some(_) => Err(Error::bigquery_restriction(None, message)),
        None => Ok(()),
    }
}

fn reject_unsupported_load_data_clause(stmt: &ast::AuxLoadDataStatement) -> Result<()> {
    if let Some(partitions) = &stmt.partitions {
        return Err(Error::unsupported(format!(
            "the {} clause of LOAD DATA (BigQuery accepts it, but whether its filter may name only \
             the destination's columns, as in GoogleSQL, is not known)",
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
