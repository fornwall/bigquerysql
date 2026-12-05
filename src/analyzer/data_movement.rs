use super::Analyzer;
use super::ddl::{CreateTableAst, CreateTableParts, identifier_vector};
use super::hint_or_option::an_option_name_the_site_refuses_unpositioned;
use super::{WrittenStatement, output_columns};
use crate::ast;
use crate::error::{Error, Result};
use crate::product::data_movement::{
    EXPORT_DATA_URI, EXPORT_METADATA_READS_ICEBERG_ONLY, LOAD_DATA_CREATES_NO_ICEBERG_TABLE,
    LOAD_DATA_TEMP_TABLE_NEEDS_A_SESSION, LOAD_DATA_URIS, LOAD_DATA_URIS_ARE_MISSING, Movement,
    missing_export_data_option, names_an_iceberg_table_option,
};
use crate::product::ddl_option::OptionSite;
use crate::resolved as r;

const EXPORT_DATA_PRODUCER: &str = "$export_data";

fn written_options(list: Option<&ast::OptionsList>) -> &[ast::OptionsEntry] {
    list.map_or(&[][..], |list| list.entries.as_slice())
}

fn is_written(entries: &[ast::OptionsEntry], name: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.name.name.eq_ignore_ascii_case(name))
}

fn insertion_mode(written: ast::LoadInsertionMode) -> r::LoadInsertionMode {
    match written {
        ast::LoadInsertionMode::Into => r::LoadInsertionMode::Into,
        ast::LoadInsertionMode::Overwrite => r::LoadInsertionMode::Overwrite,
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_export_data(
        &mut self,
        stmt: &ast::ExportDataStatement,
    ) -> Result<r::Statement> {
        let entries = written_options(stmt.options.as_ref());
        for entry in entries
            .iter()
            .filter(|entry| entry.name.name.eq_ignore_ascii_case(EXPORT_DATA_URI))
        {
            self.resolve_a_request_option(entry, OptionSite::ExportData)?;
        }
        the_connection_the_movement_refuses(Movement::ExportData, stmt.with_connection.as_ref())?;
        if !is_written(entries, EXPORT_DATA_URI) {
            return Err(Error::product_restriction(
                None,
                missing_export_data_option(EXPORT_DATA_URI),
            ));
        }

        let query = stmt
            .query
            .as_ref()
            .expect("`parse_export_data_statement` gives every EXPORT DATA statement a query");
        let (scan, namelist) = self.resolve_statement_query(query, EXPORT_DATA_PRODUCER)?;
        let is_value_table = super::select_as::is_value_table(&namelist);
        let output_column_list = output_columns(&namelist);

        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionSite::ExportData))?;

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
        let entries = written_options(stmt.options.as_ref());
        an_option_name_the_site_refuses_unpositioned(Some(OptionSite::ExportModel), entries)?;
        the_connection_the_movement_refuses(Movement::ExportModel, stmt.with_connection.as_ref())?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), Some(OptionSite::ExportModel))?;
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
        the_connection_the_movement_refuses(
            Movement::ExportMetadata,
            stmt.with_connection.as_ref(),
        )?;
        self.scan_table(&stmt.name, None)?;
        Err(Error::product_restriction(
            None,
            EXPORT_METADATA_READS_ICEBERG_ONLY,
        ))
    }

    pub(super) fn resolve_load_data(
        &mut self,
        stmt: &ast::AuxLoadDataStatement,
    ) -> Result<r::Statement> {
        the_connection_the_movement_refuses(Movement::LoadData, stmt.with_connection.as_ref())?;
        let from_files = &stmt.from_files.options.entries;
        an_option_name_the_site_refuses_unpositioned(
            Some(OptionSite::LoadDataFromFiles),
            from_files,
        )?;
        let from_files_option_list = from_files
            .iter()
            .map(|entry| self.resolve_a_request_option(entry, OptionSite::LoadDataFromFiles))
            .collect::<Result<Vec<_>>>()?;
        an_iceberg_table_option_load_data_refuses(written_options(stmt.options.as_ref()))?;
        if stmt.is_temp_table
            && self.analyze_options.temporary_table_holder()
                == crate::service::session::TemporaryTableHolder::NoneForALoneStatement
        {
            return Err(Error::product_restriction(
                None,
                LOAD_DATA_TEMP_TABLE_NEEDS_A_SESSION,
            ));
        }
        if stmt.is_temp_table {
            return Err(Error::unsupported(
                "resolving LOAD DATA INTO TEMP TABLE in a script or session",
            ));
        }
        if !is_written(from_files, LOAD_DATA_URIS) {
            return Err(Error::product_restriction(None, LOAD_DATA_URIS_ARE_MISSING));
        }
        a_load_data_clause_the_fork_does_not_model(stmt)?;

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
                scope: ast::CreateScope::Default,
                is_or_replace: false,
                is_if_not_exists: false,
                query: None,
                like_path: None,
            },
            WrittenStatement::LoadData,
        )?;
        assert!(
            query.is_none() && with_partition_columns.is_none(),
            "LOAD DATA passes neither a query nor a WITH PARTITION COLUMNS clause to the base",
        );

        Ok(r::Statement::LoadData(r::LoadDataStmt {
            hint_list: Vec::new(),
            insertion_mode: insertion_mode(stmt.insertion_mode),
            base,
            partition_by_list,
            cluster_by_list,
            from_files_option_list,
        }))
    }
}

fn the_connection_the_movement_refuses(
    movement: Movement,
    clause: Option<&ast::WithConnectionClause>,
) -> Result<()> {
    match (clause, movement.connection_refusal()) {
        (Some(_), Some(sentence)) => Err(Error::product_restriction(None, sentence)),
        _ => Ok(()),
    }
}

fn a_load_data_clause_the_fork_does_not_model(stmt: &ast::AuxLoadDataStatement) -> Result<()> {
    if let Some(partitions) = &stmt.partitions {
        return Err(Error::unsupported(format!(
            "the {} clause of {} (the service accepts it -- the statement answers what the \
             same statement without the clause answers -- and upstream resolves its filter \
             into `partition_filter`, over a scope of the destination's own columns that no \
             measured statement pins)",
            if partitions.is_overwrite {
                "OVERWRITE PARTITIONS"
            } else {
                "PARTITIONS"
            },
            Movement::LoadData.written()
        )));
    }
    if stmt.with_partition_columns.is_some() {
        return Err(Error::unsupported(format!(
            "the WITH PARTITION COLUMNS clause of {} (upstream shares it with CREATE EXTERNAL \
             TABLE through the create-table base, and no BigQuery reply to one on a LOAD \
             DATA has been measured)",
            Movement::LoadData.written()
        )));
    }
    Ok(())
}

fn an_iceberg_table_option_load_data_refuses(entries: &[ast::OptionsEntry]) -> Result<()> {
    if entries
        .iter()
        .any(|entry| names_an_iceberg_table_option(&entry.name.name))
    {
        return Err(Error::product_restriction(
            None,
            LOAD_DATA_CREATES_NO_ICEBERG_TABLE,
        ));
    }
    Ok(())
}
