//! What BigQuery reads and evaluates for a request before it analyzes the statement.

use super::hint_or_option::{option_entries, reject_unpositioned_option_names};
use super::table_prefetch::sort_in_path_order;
use super::{Analyzer, known_value, statement};
use crate::analysis::Analysis;
use crate::ascii::AsciiCase as _;
use crate::ast::catalog_paths::{CatalogTablePath, snapshots_in_source_order};
use crate::ast::visit::Node;
use crate::ast::{self, StatementKind as S};
use crate::bigquery::clauses::{
    clause_error, connection_found_before_analysis, missing_connection, unnamed_connection,
};
use crate::bigquery::ddl_option::{OptionTarget, set_before_analysis};
use crate::bigquery::object_name::name_error;
use crate::bigquery::option_setting::failed_to_set;
use crate::bigquery::post_resolver::AnalysisRoot;
use crate::bigquery::resource::validate_kms_key_name;
use crate::bigquery::tables_before_analysis::{
    TableLookup, invalid_location, kms_keys_read_before_analysis, tables_looked_up_before_analysis,
};
use crate::catalog::{Catalog, evaluated_request_option};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::options::AnalyzeOptions;
use crate::resolved as r;

/// A statement to analyze for a request.
///
/// Each step resolves names with an analyzer of its own, so that none leaves column ids
/// or parameter types behind for the analysis itself.
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    statement: &'a ast::Statement,
    sql: &'a str,
    catalog: &'a dyn Catalog,
    options: &'a AnalyzeOptions,
}

impl<'a> Request<'a> {
    pub(crate) fn new(
        statement: &'a ast::Statement,
        sql: &'a str,
        catalog: &'a dyn Catalog,
        options: &'a AnalyzeOptions,
    ) -> Self {
        Request {
            statement,
            sql,
            catalog,
            options,
        }
    }

    fn analyzer(&self) -> Analyzer<'a> {
        Analyzer::new(
            self.catalog,
            self.sql,
            Node::Statement(self.statement),
            self.options,
        )
    }

    pub(crate) fn analyze(&self) -> Result<Analysis> {
        self.refuse_to_follow_a_temporary_function()?;
        let keys = if kms_keys_read_before_analysis(self.statement).is_empty() {
            Vec::new()
        } else {
            self.evaluate_before_routing()?
        };
        self.check_location()
            .and_then(|()| self.analyze_after_reads(keys))
            .map_err(|error| self.error_before_analysis_or(error))
    }

    /// The error that BigQuery reports before it analyzes the statement, or else `failure`.
    ///
    /// BigQuery first extracts the tables that a statement reads, which one that is
    /// [not supported](Node::first_unsupported_table) ends, then evaluates the snapshot times,
    /// sets some options, and checks the clauses and the names. The analysis rejects each of
    /// these too, so only a failing statement can have one of these errors.
    pub(crate) fn error_before_analysis_or(&self, failure: Error) -> Error {
        let error = self
            .unsupported_table()
            .or_else(|| {
                let refused = unnamed_connection(self.statement)
                    .or_else(|| self.set_options().err())
                    .or_else(|| clause_error(self.statement))
                    .or_else(|| self.check_location().err())
                    .or_else(|| {
                        let in_script_or_session = self.options.in_script_or_session;
                        name_error(Node::Statement(self.statement), in_script_or_session)
                    })?;
                Some(self.evaluate_snapshot_times().err().unwrap_or(refused))
            })
            .or_else(|| match &self.statement.unhinted().kind {
                S::CreateTable(create) => {
                    missing_connection(create)?;
                    self.evaluate_snapshot_times().err()
                }
                _ => None,
            })
            .unwrap_or(failure);
        let error = match &self.statement.kind {
            // BigQuery runs the statement as a script.
            S::Call(_) | S::CreateProcedure(_) if !self.options.in_script_or_session => {
                error.of_script_step(self.statement.span)
            }
            _ => error,
        };
        error.with_source(self.sql)
    }

    /// Sets the options that BigQuery sets before it analyzes the statement.
    fn set_options(&self) -> Result<()> {
        let mut analyzer = self.analyzer();
        for (target, entries) in lists_set_before_analysis(self.statement.unhinted()) {
            reject_unpositioned_option_names(target, entries)?;
            for entry in entries {
                if let Some(option) = set_before_analysis(target, entry) {
                    analyzer.set_option(entry, &option)?;
                }
            }
        }
        Ok(())
    }

    fn unsupported_table(&self) -> Option<Error> {
        Node::Statement(self.statement).first_unsupported_table()
    }

    fn unsupported_table_or(&self, failure: Error) -> Error {
        let error = self.unsupported_table().unwrap_or(failure);
        error.with_source(self.sql)
    }

    fn analyze_after_reads(&self, keys: Vec<r::Value>) -> Result<Analysis> {
        match tables_looked_up_before_analysis(self.statement) {
            Some(reads) => {
                self.look_up_tables(&reads)?;
                if !keys.is_empty() {
                    self.check_snapshot_windows(&reads)?;
                }
            }
            None => self.read_called_routines()?,
        }
        validate_kms_keys(self.statement, &keys)?;
        let mut analyzer = self.analyzer();
        let mut resolved = statement::resolve(&mut analyzer, self.statement)?;
        if !keys.is_empty() {
            set_kms_keys(&mut resolved, keys)?;
        }
        statement::finish_analysis(
            &mut analyzer,
            resolved,
            self.sql,
            AnalysisRoot::Statement,
            Some(self.catalog),
        )
    }

    /// Evaluates the snapshot times of the statement and the options that BigQuery sets before
    /// analysis, its `kms_key_name` through the catalog's request option hook.
    pub(crate) fn evaluate_before_routing(&self) -> Result<Vec<r::Value>> {
        self.evaluate_snapshot_times()
            .and_then(|()| self.set_options())
            .and_then(|()| self.evaluate_kms_keys())
            .map_err(|error| self.unsupported_table_or(error))
    }

    fn evaluate_kms_keys(&self) -> Result<Vec<r::Value>> {
        kms_keys_read_before_analysis(self.statement)
            .into_iter()
            .map(|entry| {
                let option = self.analyzer().in_request_time_zone(|analyzer| {
                    analyzer.resolve_option(entry, OptionTarget::Table)
                })?;
                let failed = failed_to_set("kms_key_name");
                evaluated_request_option(self.catalog, &option.value, &failed)
            })
            .collect()
    }

    /// Evaluates the snapshot times of the statement, once BigQuery has read the clauses that it
    /// reads first.
    fn evaluate_snapshot_times(&self) -> Result<()> {
        match &self.statement.kind {
            S::CreateProcedure(_) => return Ok(()),
            S::CreateTable(create) => {
                super::ddl::reject_malformed_created_name("table", &create.name, create.scope)?;
            }
            S::CreateModel(create) => {
                super::ddl::reject_malformed_model(create)?;
            }
            S::CreateSnapshotTable(create) => {
                super::ddl::reject_replacing_a_snapshot(create)?;
            }
            _ => {}
        }
        if let Some(error) = unnamed_connection(self.statement) {
            return Err(error);
        }
        evaluate_snapshot_times(
            &mut self.analyzer(),
            Node::Statement(self.statement),
            &Node::Statement(self.statement).catalog_table_paths(),
        )
    }

    pub(crate) fn look_up_tables(&self, reads: &TableLookup<'_>) -> Result<()> {
        let mut analyzer = self.analyzer();
        analyzer
            .look_up_tables(reads)
            .map_err(|error| error.with_source(self.sql))?;
        if let S::CreateView(create) = &self.statement.unhinted().kind
            && create.kind == ast::ViewKind::Materialized
            && let Some(query) = &create.query
        {
            crate::bigquery::materialized_view_sources::read(query, self.catalog)?;
        }
        Ok(())
    }

    /// BigQuery creates no function that stays after a temporary one, and says so before anything
    /// else.
    fn refuse_to_follow_a_temporary_function(&self) -> Result<()> {
        use ast::StatementKind as S;
        let created = match &self.statement.unhinted().kind {
            S::CreateFunction(create) if create.scope != ast::CreateScope::Temporary => {
                "CREATE FUNCTION"
            }
            S::CreateTableFunction(_) => "CREATE TABLE FUNCTION",
            _ => return Ok(()),
        };
        if !self.options.follows_temporary_function {
            return Ok(());
        }
        let error = invalid!(
            self.statement.span,
            "{created} statement cannot be combined with CREATE TEMP FUNCTION statements"
        );
        Err(error.with_source(self.sql))
    }

    pub(crate) fn check_before_target_dataset(&self) -> Result<()> {
        self.refuse_to_follow_a_temporary_function()?;
        self.evaluate_before_routing()?;
        if let Some(error) = clause_error(self.statement) {
            return Err(error.with_source(self.sql));
        }
        if let S::CreateFunction(_) | S::CreateTableFunction(_) | S::CreateProcedure(_) =
            self.statement.unhinted().kind
        {
            if let Some(reads) = tables_looked_up_before_analysis(self.statement) {
                self.look_up_tables(&reads)?;
            }
            let connection =
                connection_found_before_analysis(self.statement, self.options.in_script_or_session);
            self.analyzer().look_up_connection(connection)?;
        }
        Ok(())
    }

    /// Finds a query's tables as they were at their snapshot times, which checks those against the
    /// tables' time travel windows.
    fn check_snapshot_windows(&self, reads: &TableLookup<'_>) -> Result<()> {
        let mut analyzer = self.analyzer();
        let mut tables = reads.reader.catalog_table_paths();
        sort_in_path_order(&mut tables, |table| table.path);
        for table in tables {
            if let Some(clause) = table.for_system_time {
                analyzer.resolve_query_for_system_time(table.path, clause)?;
            }
        }
        Ok(())
    }

    /// Reads the bodies of the stored routines that a statement without tables to look up first
    /// calls, ahead of the statement's own names.
    fn read_called_routines(&self) -> Result<()> {
        match self.statement.kind {
            S::CreateProcedure(_) | S::Call(_) => Ok(()),
            _ => self
                .analyzer()
                .read_stored_bodies(Vec::new(), Node::Statement(self.statement)),
        }
    }

    /// Looks up what a stored routine's statement reads, ahead of its body.
    pub(crate) fn look_up_routine_reads(&self) -> Result<()> {
        let statement = Node::Statement(self.statement);
        let mut analyzer = self.analyzer();
        analyzer
            .find_views_among(statement.catalog_table_paths(), &[])
            .and_then(|views| analyzer.read_stored_bodies(views, statement))
            .map_err(|error| error.with_source(self.sql))
    }

    fn check_location(&self) -> Result<()> {
        use ast::StatementKind as S;
        let creates_a_dataset = matches!(
            self.statement.kind,
            S::CreateSchema(_) | S::CreateExternalSchema(_) | S::Undrop(_)
        );
        let lists = lists_set_before_analysis(self.statement);
        let Some(&(target, entries)) = lists.first().filter(|_| creates_a_dataset) else {
            return Ok(());
        };
        let is_location =
            |entry: &&ast::OptionsEntry| entry.name.as_str().eq_ignore_case("location");
        let Some(entry) = entries.iter().rfind(is_location) else {
            return Ok(());
        };
        let option = self.analyzer().resolve_option(entry, target)?;
        let value = match known_value(&option.value, self.options) {
            Some(value) => value.clone(),
            None => {
                let failed = failed_to_set("location");
                evaluated_request_option(self.catalog, &option.value, &failed)?
            }
        };
        match &value {
            r::Value::String(text)
                if crate::system_variable::canonical_location(text).is_none() =>
            {
                let start = self.statement.span.start;
                Err(invalid!(
                    Span::new(start, start),
                    "{}",
                    invalid_location(text)
                ))
            }
            _ => Ok(()),
        }
    }
}

/// The lists of `statement` with options that BigQuery sets before it analyzes the statement.
fn lists_set_before_analysis(
    statement: &ast::Statement,
) -> Vec<(OptionTarget, &[ast::OptionsEntry])> {
    use OptionTarget as O;
    use ast::StatementKind as S;
    let (target, list) = match &statement.kind {
        S::CreateTable(create) => (O::Table, create.options.as_ref()),
        S::CreateSnapshotTable(create) if !create.is_or_replace => {
            (O::SnapshotTable, create.options.as_ref())
        }
        S::CreateView(create) if create.kind == ast::ViewKind::Materialized => {
            (O::MaterializedView, create.options.as_ref())
        }
        S::CreateSchema(create) if !create.is_or_replace => (O::Schema, create.options.as_ref()),
        S::CreateExternalSchema(create) if !create.is_or_replace => {
            (O::ExternalSchema, Some(&create.options))
        }
        S::CreateIndex(create) if create.index_type == ast::IndexType::Vector => {
            (O::VectorIndex, create.options.as_ref())
        }
        S::CreateFunction(create) => (O::of_function(create), create.options.as_ref()),
        S::CreateModel(create) => (O::CreateModel, create.options.as_ref()),
        S::Undrop(undrop) => (O::UndropSchema, undrop.options.as_ref()),
        S::ExportData(export) => (O::ExportData, export.options.as_ref()),
        S::LoadData(load) => {
            return vec![
                (O::LoadDataFromFiles, &load.from_files.options),
                (O::LoadDataTable, option_entries(load.options.as_ref())),
            ];
        }
        S::Alter(alter) => return super::alter::option_lists(alter),
        _ => return Vec::new(),
    };
    vec![(target, option_entries(list))]
}

pub(crate) fn read_snapshot_times(
    node: Node<'_>,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    if let Node::Statement(statement) = node {
        let request = Request::new(statement, sql, catalog, options);
        return request
            .evaluate_snapshot_times()
            .map_err(|error| request.unsupported_table_or(error));
    }
    let mut analyzer = Analyzer::new(catalog, sql, node, options);
    evaluate_snapshot_times(&mut analyzer, node, &node.catalog_table_paths())
        .map_err(|error| error.with_source(sql))
}

fn evaluate_snapshot_times(
    analyzer: &mut Analyzer<'_>,
    node: Node<'_>,
    tables: &[CatalogTablePath<'_>],
) -> Result<()> {
    for node in node.descendants() {
        if let Node::TableDataSource(source) = node
            && let Some(clause) = &source.for_system_time
        {
            analyzer.read_snapshot_time(&source.path, clause)?;
        }
    }
    for (path, clause) in snapshots_in_source_order(tables) {
        analyzer.read_snapshot_time(path, clause)?;
    }
    Ok(())
}

/// A job writing a permanent table checks the last key after routing and before analysis.
/// A materialized view checks it after its labels.
fn validate_kms_keys(statement: &ast::Statement, values: &[r::Value]) -> Result<()> {
    let name = match values.last() {
        Some(r::Value::String(name)) if !name.is_empty() => name,
        _ => return Ok(()),
    };
    let job = match &statement.unhinted().kind {
        S::CreateTable(_) => "CREATE TABLE AS SELECT",
        S::LoadData(load) if !load.is_temp => "LOAD DATA",
        _ => return Ok(()),
    };
    validate_kms_key_name(name)
        .map_err(|message| Error::analysis(AnalysisKind::InvalidValue, message))?;
    Err(Error::unsupported(format!(
        "a well-formed Cloud KMS key name on {job}: BigQuery next checks the \
         key's location against the dataset's and then looks the key up in Cloud KMS",
    )))
}

fn set_kms_keys(statement: &mut r::Statement, keys: Vec<r::Value>) -> Result<()> {
    let options = match statement {
        r::Statement::CreateTableAsSelect(create) => &mut create.base.option_list,
        r::Statement::CreateMaterializedView(create) => &mut create.base.option_list,
        r::Statement::LoadData(load) => &mut load.base.option_list,
        _ => {
            return Err(Error::analysis(
                AnalysisKind::CatalogFailure,
                "Evaluated keys have no resolved option list",
            ));
        }
    };
    let options: Vec<_> = options
        .iter_mut()
        .filter(|option| option.name.eq_ignore_case("kms_key_name"))
        .collect();
    if options.len() != keys.len() {
        return Err(Error::analysis(
            AnalysisKind::CatalogFailure,
            "Request option evaluation count did not match resolved options",
        ));
    }
    for (option, key) in options.into_iter().zip(keys) {
        option.set_evaluated_value(key);
    }
    Ok(())
}
