//! What BigQuery reads and evaluates for a request before it analyzes the statement.

use super::table_prefetch::{sort_tables_in_path_order, statement_catalog_tables};
use super::{Analyzer, folded_constant, statement};
use crate::analysis::Analysis;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::catalog_paths::{CatalogTablePath, snapshots_in_source_order};
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::option_setting::{constant_value_set_before_analysis, failed_to_set};
use crate::bigquery::post_resolver::AnalysisRoot;
use crate::bigquery::resource::{KmsKeyNameScope, validate_kms_key_name};
use crate::bigquery::tables_before_analysis::{
    TableLookup, failed_to_set_location, invalid_location, kms_keys_read_before_analysis,
    location_read_before_analysis, string_literal_table_error_or, tables_looked_up_before_analysis,
    unrecognized_location_name,
};
use crate::catalog::{Catalog, SnapshotChecks};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::options::AnalyzeOptions;
use crate::resolved as r;

/// A statement to analyze for a request.
///
/// Each step resolves names with an analyzer of its own, so that none leaves column ids,
/// parameter types or warnings behind for the analysis itself.
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub(crate) statement: &'a ast::Statement,
    pub(crate) sql: &'a str,
    pub(crate) catalog: &'a dyn Catalog,
    pub(crate) options: &'a AnalyzeOptions,
}

impl<'a> Request<'a> {
    fn analyzer(&self) -> Analyzer<'a> {
        Analyzer::new(
            self.catalog,
            self.sql,
            Node::Statement(self.statement),
            self.options,
        )
    }

    pub(crate) fn analyze(&self) -> Result<Analysis> {
        self.analyze_after_reads()
            .map_err(|error| self.statement_error(error))
    }

    fn statement_error(&self, error: Error) -> Error {
        string_literal_table_error_or(self.statement, self.sql, error.with_source(self.sql))
    }

    fn analyze_after_reads(&self) -> Result<Analysis> {
        self.check_location()?;
        let keys = if kms_keys_read_before_analysis(self.statement).is_empty() {
            Vec::new()
        } else {
            self.evaluate_before_routing()?
        };
        match tables_looked_up_before_analysis(self.statement) {
            Some(reads) => {
                self.look_up_tables(&reads)?;
                if !keys.is_empty() {
                    self.check_snapshot_windows(&reads)?;
                }
            }
            None => self.read_called_routines()?,
        }
        let is_materialized_view = matches!(
            &self.statement.unhinted().kind,
            ast::StatementKind::CreateView(view) if view.kind == ast::ViewKind::Materialized
        );
        if !is_materialized_view {
            validate_kms_keys(&keys)?;
        }
        let mut analyzer = self.analyzer();
        analyzer.prefetch.root = Some(Node::Statement(self.statement));
        let mut resolved = statement::resolve(&mut analyzer, self.statement)?;
        if !keys.is_empty() {
            set_kms_keys(&mut resolved, keys)?;
        }
        statement::finish_analysis(
            analyzer,
            resolved,
            self.sql,
            AnalysisRoot::Statement,
            Some(self.catalog),
        )
    }

    /// Evaluates the snapshot times of the statement, then its `kms_key_name` options through the
    /// catalog's request option hook.
    pub(crate) fn evaluate_before_routing(&self) -> Result<Vec<r::Value>> {
        self.read_snapshot_times()?;
        let entries = kms_keys_read_before_analysis(self.statement);
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let options = self.options.clone();
        let options = match self.catalog.request_option_time_zone() {
            Some(zone) => options.with_default_time_zone(zone),
            None => options,
        };
        let request = Request {
            statement: self.statement,
            sql: self.sql,
            catalog: self.catalog,
            options: &options,
        };
        entries
            .into_iter()
            .map(|entry| {
                let option = request
                    .analyzer()
                    .resolve_request_option(entry, OptionTarget::Table)
                    .map_err(|error| error.with_source(self.sql))?;
                match crate::catalog::evaluated_request_option(self.catalog, &option)? {
                    value @ (r::Value::String(_) | r::Value::Null) => Ok(value),
                    _ => Err(Error::catalog_failure(
                        None,
                        "Request option evaluator returned a non-STRING kms_key_name",
                    )),
                }
            })
            .collect()
    }

    fn read_snapshot_times(&self) -> Result<()> {
        let created_name = match &self.statement.kind {
            ast::StatementKind::CreateProcedure(_) => return Ok(()),
            ast::StatementKind::CreateTable(create) => {
                super::ddl::reject_malformed_created_name("table", &create.name, create.scope)
            }
            _ => Ok(()),
        };
        created_name
            .and_then(|()| {
                evaluate_snapshot_times(
                    &mut self.analyzer(),
                    Node::Statement(self.statement),
                    &statement_catalog_tables(self.statement),
                )
            })
            .map_err(|error| self.statement_error(error))
    }

    pub(crate) fn look_up_tables(&self, reads: &TableLookup<'_>) -> Result<()> {
        let mut analyzer = self.analyzer();
        analyzer.history_timestamps = match reads.view_kind {
            Some(ast::ViewKind::View) => analyzer.stored_body_history_timestamps(),
            _ => r::HistoryBoundsEvaluation::AtStatementTime,
        };
        analyzer
            .look_up_tables(reads)
            .map_err(|error| error.with_source(self.sql))?;
        if reads.view_kind == Some(ast::ViewKind::Materialized) {
            crate::bigquery::materialized_view_sources::read(reads.query, self.catalog)?;
        }
        Ok(())
    }

    /// Resolves the snapshot times of a query's tables, which checks them against the tables'
    /// time travel windows.
    fn check_snapshot_windows(&self, reads: &TableLookup<'_>) -> Result<()> {
        let mut analyzer = self.analyzer();
        analyzer.history_timestamps = r::HistoryBoundsEvaluation::AtStatementTime;
        let mut tables = Node::Query(reads.query).catalog_table_paths();
        sort_tables_in_path_order(&mut tables);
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
            ast::StatementKind::CreateProcedure(_) | ast::StatementKind::Call(_) => Ok(()),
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
            .find_views_among(statement_catalog_tables(self.statement))
            .and_then(|views| analyzer.read_stored_bodies(views, statement))
            .map_err(|error| error.with_source(self.sql))
    }

    fn check_location(&self) -> Result<()> {
        let Some((entry, target)) = location_read_before_analysis(self.statement) else {
            return Ok(());
        };
        if let ast::Expr::Path(path) = &entry.value {
            return Err(Error::name_not_found(
                Some(entry.value.span()),
                unrecognized_location_name(&path.names[0].name),
            ));
        }
        let option = self
            .analyzer()
            .resolve_evaluated_option(entry, target)
            .map_err(|error| match error.analysis_kind() {
                Some(AnalysisKind::NameNotFound) => {
                    Error::name_not_found(error.span(), failed_to_set_location(error.message()))
                }
                _ => error,
            })?;
        constant_value_set_before_analysis(&option)?;
        let Some(value) = folded_constant(&option.value) else {
            return Err(Error::unsupported(
                "a location BigQuery evaluates before it analyzes the statement, written as an \
                 expression this analyzer cannot fold",
            ));
        };
        match &*value {
            r::Value::String(text)
                if crate::system_variable::canonical_location(text).is_none() =>
            {
                let start = self.statement.span.start;
                Err(Error::bigquery_restriction(
                    Some(Span::new(start, start)),
                    invalid_location(text),
                ))
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn read_snapshot_times(
    node: Node<'_>,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    if let Node::Statement(statement) = node {
        let request = Request {
            statement,
            sql,
            catalog,
            options,
        };
        return request.read_snapshot_times();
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
        let (path, clause) = match node {
            Node::CloneDataSource(source) => (&source.path, &source.for_system_time),
            Node::CopyDataSource(source) => (&source.path, &source.for_system_time),
            _ => continue,
        };
        if let Some(clause) = clause {
            let expression = analyzer.resolve_ddl_snapshot_expression(clause)?;
            analyzer.read_table_snapshot_before_type(
                path,
                &expression,
                SnapshotChecks::TimeOnly,
            )?;
        }
    }
    for (path, clause) in snapshots_in_source_order(tables) {
        analyzer.evaluate_query_snapshot_time(path, clause)?;
    }
    Ok(())
}

impl Analyzer<'_> {
    pub(super) fn resolve_request_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: OptionTarget,
    ) -> Result<r::ResolvedOption> {
        let option = self
            .resolve_evaluated_option(entry, target)
            .map_err(|error| request_option_error(error, entry, self.analyze_options))?;
        constant_value_set_before_analysis(&option)?;
        Ok(option)
    }
}

fn request_option_error(
    mut error: Error,
    entry: &ast::OptionsEntry,
    analyze_options: &AnalyzeOptions,
) -> Error {
    if error.analysis_kind() == Some(AnalysisKind::ParameterNotFound)
        && let crate::QueryParameters::Positional(declared) = analyze_options.query_parameters()
    {
        let mut missing = None;
        let mut provided = 0;
        for node in Node::Expr(&entry.value).descendants() {
            if let Some(ast::Expr::PositionalParameter { position, span }) = node.as_expr() {
                if Some(*span) == error.span() {
                    missing = Some(position);
                }
                if *position as usize <= declared.len() {
                    provided = provided.max(*position);
                }
            }
        }
        if let Some(position) = missing {
            *error.message_mut() =
                format!("Query parameter number {position} is not defined ({provided} provided)");
        }
    }
    let suffix = format!("; {}", failed_to_set(&entry.name.name));
    if error.analysis_kind().is_some() && !error.message().contains(&suffix) {
        error.message_mut().push_str(&suffix);
    }
    error
}

fn validate_kms_keys(values: &[r::Value]) -> Result<()> {
    let name = match values.last() {
        Some(r::Value::String(name)) if !name.is_empty() => name,
        _ => return Ok(()),
    };
    validate_kms_key_name(name, KmsKeyNameScope::Table)
        .map_err(|message| Error::invalid_value(None, message))?;
    Err(Error::unsupported(
        "a well-formed Cloud KMS key name on CREATE TABLE AS SELECT: BigQuery next checks the \
         key's location against the dataset's and then looks the key up in Cloud KMS",
    ))
}

fn set_kms_keys(statement: &mut r::Statement, keys: Vec<r::Value>) -> Result<()> {
    let options = match statement {
        r::Statement::CreateTableAsSelect(create) => &mut create.base.option_list,
        r::Statement::CreateMaterializedView(create) => &mut create.base.option_list,
        _ => {
            return Err(Error::catalog_failure(
                None,
                "Evaluated keys have no resolved option list",
            ));
        }
    };
    let options: Vec<_> = options
        .iter_mut()
        .filter(|option| option.name.eq_ignore_case("kms_key_name"))
        .collect();
    if options.len() != keys.len() {
        return Err(Error::catalog_failure(
            None,
            "Request option evaluation count did not match resolved options",
        ));
    }
    for (option, key) in options.into_iter().zip(keys) {
        option.set_evaluated_value(key);
    }
    Ok(())
}
