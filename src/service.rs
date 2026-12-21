//! What BigQuery checks around analysis when it runs a request, for programs that execute SQL,
//! such as the [smallquery](https://github.com/fornwall/smallquery) emulator.
//!
//! The crate root analyzes SQL as the BigQuery language defines it. A program that also runs
//! requests needs the rules BigQuery applies around that analysis, with the exact messages it
//! returns: what it evaluates in a request and [looks up](prefetch) before analyzing it, how
//! it [analyzes again](stored_body) the stored query of a view, the body of a routine and the
//! definition of a property graph when a statement reads them, which statement type a job
//! reports, how [scripts](script), [sessions](session), [system variables](system_variable),
//! [locations](location) and [datasets and tables](resource) behave, and the
//! [messages](message) of errors an executor detects itself. None of it is needed to parse or
//! analyze SQL.

use crate::{Analysis, AnalyzeOptions, Catalog, Error, Result, analyzer, ast};

pub use crate::analyzer::tvf::relation_schema_text;
pub use crate::bigquery::statement_type::{StatementCategory, StatementType};
pub use crate::script::{RequestShape, defines_procedure, request_shape};

/// Analyzes a parsed statement as BigQuery does when a request runs it: as
/// [`analyze_parsed`](crate::analyze_parsed) does, after the lookups and evaluations BigQuery
/// performs first, such as of the tables a query reads and of the snapshot times and
/// encryption keys the statement names, whose errors take precedence.
///
/// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_request(
    statement: &ast::Statement,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::analyze_request(statement, sql, catalog, options)
}

/// Evaluates what BigQuery evaluates in a request before it decides where to run it: the
/// statement's snapshot times and encryption keys, through the catalog's hooks.
pub fn evaluate_before_routing(
    statement: &ast::Statement,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    read_snapshot_times(statement, sql, catalog, options)?;
    let key_entries =
        crate::bigquery::tables_before_analysis::kms_keys_read_before_analysis(statement);
    analyzer::key_before_analysis::evaluate_kms_keys(
        statement,
        key_entries,
        sql,
        catalog,
        options,
    )?;
    Ok(())
}

/// Evaluates the statement's `FOR SYSTEM_TIME AS OF` snapshot times through
/// [`Catalog::read_table_snapshot`], as BigQuery does before it resolves the tables the
/// statement names.
pub fn read_snapshot_times(
    statement: &ast::Statement,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::table_prefetch::read_snapshot_times_before_ids(statement, sql, catalog, options)
}

/// Evaluates the snapshot times in an expression, as [`read_snapshot_times`] does in a
/// statement.
pub fn read_expression_snapshot_times(
    expression: &ast::Expr,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::table_prefetch::read_expression_snapshot_times_before_ids(
        expression, sql, catalog, options,
    )
}

/// The error BigQuery reports for `ALTER TABLE IF EXISTS` with a schema or constraint change,
/// which do not support `IF EXISTS`; `None` for any other statement.
///
/// BigQuery reports it before it checks any name in the statement, so a program that checks
/// names before analysis checks this first.
pub fn alter_table_if_exists_error(statement: &ast::Statement, sql: &str) -> Option<Error> {
    let ast::StatementKind::Alter(alter) = &statement.kind else {
        return None;
    };
    analyzer::alter::rejected_if_exists(alter).map(|error| error.with_source(sql))
}

/// The error BigQuery reports for an `ALTER VIEW` action that views do not support, such as
/// `ADD COLUMN`; `None` for any other statement.
pub fn alter_view_action_error(statement: &ast::Statement, sql: &str) -> Option<Error> {
    let ast::StatementKind::Alter(alter) = &statement.kind else {
        return None;
    };
    analyzer::alter::rejected_view_action(alter).map(|error| error.with_source(sql))
}

/// Checks the options of a `CREATE PROCEDURE` statement, `statement` as parsed from `sql` and
/// `resolved` as analyzed with
/// [`AnalyzeOptions::with_deferred_procedure_options`], which leaves these checks out.
///
/// BigQuery checks a procedure's options after the statements of its body, which analysis
/// does not resolve; a program that checks the body itself calls this afterwards, so that it
/// reports an error in the body ahead of one in the options, as BigQuery does.
pub fn validate_procedure_options(
    statement: &ast::CreateProcedureStatement,
    sql: &str,
    resolved: &crate::resolved::CreateProcedureStmt,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::procedure_options::validate_procedure_options(
        statement, sql, resolved, catalog, options,
    )
}

/// The objects BigQuery looks up in its catalog before it analyzes a statement, for an executor
/// that fetches their metadata ahead of analysis or checks their names first, as BigQuery
/// does.
///
/// A table path names a catalog table unless it refers to a `WITH` entry or starts with a range
/// variable in scope, such as `t.arr`.
pub mod prefetch {
    use crate::ast::visit::Node;
    use crate::ast::{PathExpression, Statement};

    pub use crate::ast::catalog_paths::PrefetchedDescendants;

    /// Walks `node` and its descendants in depth-first preorder, leaving out the clauses
    /// BigQuery does not look objects up in before analysis.
    pub fn descendants(node: Node<'_>) -> PrefetchedDescendants<'_> {
        node.prefetched_descendants()
    }

    /// The paths under `node` that name catalog tables, in the order BigQuery collects them.
    pub fn catalog_table_paths(node: Node<'_>) -> Vec<&PathExpression> {
        node.catalog_paths()
    }

    /// The table paths under `node` that name no catalog table: references to a `WITH` entry
    /// and paths that start with a range variable in scope.
    pub fn local_table_paths(node: Node<'_>) -> Vec<&PathExpression> {
        node.local_table_paths()
    }

    /// For a DML statement, the table it writes to followed by every catalog table it reads;
    /// `None` for any other statement.
    pub fn dml_table_paths(statement: &Statement) -> Option<Vec<&PathExpression>> {
        let target = statement.dml_target_path()?;
        let mut paths = vec![target];
        paths.extend(Node::Statement(statement).catalog_paths());
        Some(paths)
    }

    /// The table paths [`analyze_request`](super::analyze_request) looks up before it analyzes
    /// `statement`, as BigQuery does for a query, `CREATE TABLE AS SELECT`, `CREATE VIEW` and
    /// `CREATE MATERIALIZED VIEW`; empty for any other statement.
    pub fn tables_looked_up_before_analysis(statement: &Statement) -> Vec<&PathExpression> {
        crate::analyzer::table_prefetch::tables_looked_up_first(statement)
    }
}

/// Stored bodies: the queries of views and the statements of routines and property graphs that
/// a statement reads, which BigQuery analyzes again when they are read, and the errors a
/// reading statement reports for them.
pub mod stored_body {
    use crate::{Analysis, AnalyzeOptions, Catalog, Error, Position, Result, analyzer, ast};

    pub use crate::analyzer::stored_body_reads::{NamedObjects, named_objects};
    pub use crate::bigquery::materialized_view_sources::MAX_NESTING_DEPTH;

    /// Analyzes a stored view's query as a statement reading the view does: the tables it names
    /// and the views among them first, then the query.
    ///
    /// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
    pub fn analyze_view(
        sql: &str,
        catalog: &dyn Catalog,
        options: &AnalyzeOptions,
    ) -> Result<Analysis> {
        let statement = crate::parse(sql)?;
        if let Some(reads) =
            crate::bigquery::tables_before_analysis::tables_looked_up_before_analysis(&statement)
        {
            analyzer::table_prefetch::look_up_tables_before_analysis(
                &statement, &reads, sql, catalog, options,
            )?;
        }
        analyzer::analyze(&statement, sql, catalog, options)
    }

    /// Analyzes a stored property graph's definition as a statement reading the graph does.
    ///
    /// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
    pub fn analyze_property_graph(
        sql: &str,
        catalog: &dyn Catalog,
        options: &AnalyzeOptions,
    ) -> Result<Analysis> {
        let statement = crate::parse(sql)?;
        analyzer::analyze(
            &statement,
            sql,
            catalog,
            &options.clone().reading_a_stored_property_graph(),
        )
    }

    /// Analyzes a stored routine's statement as a call reads it: what it names first, then the
    /// body.
    ///
    /// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
    pub fn analyze_routine(
        statement: &ast::Statement,
        sql: &str,
        catalog: &dyn Catalog,
        options: &AnalyzeOptions,
    ) -> Result<Analysis> {
        analyzer::table_prefetch::look_up_routine_reads(statement, sql, catalog, options)?;
        analyzer::analyze(statement, sql, catalog, options)
    }

    /// The error a statement reports when the query of a view it reads, named `written` in the
    /// statement, fails with `error`: the message names the view, and the position stays in
    /// the view's query. An error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn view_error(error: Error, written: &str) -> Error {
        error.failing_to_parse_view(written)
    }

    /// The error a call reports when the statement of the persistent function it calls fails
    /// with `error`: the message names the function's statement, and the error has no
    /// position. An error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn function_error(error: Error) -> Error {
        error.failing_to_parse_function()
    }

    /// The error a call reports when the statement of the table function it calls fails with
    /// `error`: the message names the function's statement, and the position stays in it. An
    /// error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn table_function_error(error: Error) -> Error {
        error.failing_to_parse_table_function()
    }

    /// The error for a cycle of stored bodies, or for bodies nested deeper than
    /// [`MAX_NESTING_DEPTH`], which a statement reports ahead of its own name resolution.
    #[must_use]
    pub fn too_deeply_nested() -> Error {
        Error::too_many_nested_stored_bodies()
    }

    /// Whether the error's message already names the stored body it arose in.
    #[must_use]
    pub fn names_the_body(error: &Error) -> bool {
        error.names_its_stored_body()
    }

    /// Whether a script statement reading the stored body the error names reports it without a
    /// position: always for a table function's body, and for a view's past its first line.
    #[must_use]
    pub fn unpositioned_in_script(error: &Error) -> bool {
        error.unpositioned_in_script()
    }

    /// The error with a position in the stored body it names placed as a script reports it:
    /// counted on from `statement_start`, the start of the script statement that read it.
    #[must_use]
    pub fn positioned_in_script(error: Error, statement_start: Position) -> Error {
        error.positioned_in_script_statement_at(statement_start)
    }
}

/// Scripts: the checks BigQuery applies to a script before running it, the analysis of its
/// expressions and variable types, and the rules for dynamic SQL, procedures and temporary
/// functions.
pub mod script {
    use crate::{
        AnalyzeOptions, AnalyzedType, Catalog, ExpressionAnalysis, Result, Type, analyzer, ast,
        resolved,
    };

    pub use crate::bigquery::procedure::{
        ProcedureStatementAnalysis, procedure_statement_analysis,
    };
    pub use crate::bigquery::procedure_strict_mode_is_off;
    pub use crate::bigquery::script_evaluation::{ExpressionEvaluation, expression_evaluation};
    pub use crate::script::{
        SuppliedParameters, declared_variable, declares_temporary_function,
        query_behind_temporary_functions, reject_mixed_using, reject_repeated_assignment_targets,
        reject_repeated_into_targets, reject_unsupplied_placeholders,
        statement_kind_rejected_by_dynamic_sql, validate, validate_session,
    };

    /// Analyzes an expression a script statement evaluates, such as the value a `SET`
    /// assigns, coercing it to `assigned_to` when that is given, and passes the resolved
    /// expression to `fold`.
    ///
    /// `fold` evaluates the expression if it can and returns whether it did. BigQuery reports
    /// some builtin functions it does not allow only in a script expression it cannot
    /// evaluate up front; when `fold` returns `true`, analysis drops those errors.
    pub fn analyze_expression(
        expression: &ast::Expr,
        sql: &str,
        catalog: &dyn Catalog,
        options: &AnalyzeOptions,
        assigned_to: Option<&Type>,
        fold: impl FnOnce(&resolved::Expr) -> bool,
    ) -> Result<ExpressionAnalysis> {
        analyzer::standalone::analyze_expression(
            expression,
            sql,
            catalog,
            options,
            crate::analysis::ExpressionContext::Script,
            assigned_to,
            fold,
        )
    }

    /// Resolves a parsed type with the restrictions of a script variable declaration.
    pub fn analyze_variable_type(
        ty: &ast::Type,
        sql: &str,
        catalog: &dyn Catalog,
    ) -> Result<AnalyzedType> {
        analyzer::types::resolve_variable_type(ty, catalog, sql)
            .map_err(|error| error.with_source(sql))
    }
}

/// Sessions: how paths name the `_SESSION` dataset that holds a session's temporary tables.
pub mod session {
    pub use crate::bigquery::temporary_table::{
        SessionReading, session_reading, temporary_table_name,
    };
}

/// System variables such as `@@time_zone`: their types, which are writable, and how
/// assignments to them are validated.
pub mod system_variable {
    pub use crate::system_variable::{
        SystemVariable, SystemVariableSupport, assignment_target, assignment_to_read_only,
        dataset_id_is_valid, invalid_dataset_id, invalid_time_zone, lookup,
        normalized_query_label_list,
    };
}

/// BigQuery locations: their canonical spellings, the default for datasets, and the location a
/// script selects.
pub mod location {
    pub use crate::bigquery::resource::DEFAULT_DATASET_LOCATION;
    pub use crate::system_variable::{
        canonical_location, canonical_or_given_location, initial_script_location, invalid_location,
        location_needs_string_literal,
    };
}

/// Datasets, tables and their schemas as DDL statements and the REST API validate them:
/// clustering, constraints, partitions, labels, encryption keys, field names, options and
/// grants.
pub mod resource {
    pub use crate::bigquery::dcl::{DclObjectKind, dcl_object_kind};
    pub use crate::bigquery::ddl_pseudo_column::DdlPseudoColumn;
    pub use crate::bigquery::field_name::{
        published_column_name, published_field_names, reserved_column_name_error,
        reserved_field_name_error,
    };
    pub use crate::bigquery::resource::{
        KmsKeyNameScope, MAX_RANGE_PARTITIONS, derived_name_index, range_partition_count,
        validate_constraint_name, validate_kms_key_name, validate_labels,
    };
    pub use crate::bigquery::table_schema::{
        ConstraintError, ConstraintOrigin, ForeignKeyTarget, QueryClusteringError, SchemaColumn,
        allocate_derived_names, repeated_clustering_field, too_many_clustering_fields,
        validate_clustering, validate_constraints, validate_foreign_key_target,
        validate_query_clustering,
    };
}

/// The exact texts of errors BigQuery returns for conditions an executor detects itself,
/// such as writing to a table snapshot or a value longer than its column allows.
pub mod message {
    pub use crate::bigquery::materialized_view_sources::TOO_MANY_NESTED_STORED_BODIES;
    pub use crate::bigquery::option_setting::{
        OptionList, PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, invalid_option_value,
        option_evaluation_failed,
    };
    pub use crate::bigquery::resource::provided_schema_mismatch;
    pub use crate::bigquery::table_schema::{
        CLUSTERING_WITHOUT_FIELDS, snapshot_is_immutable, value_over_maximum_length,
    };
    pub use crate::bigquery::temporary_table::SESSION_IS_NOT_ALLOWED_HERE;
    pub use crate::bigquery::time_travel::{
        TABLE_SNAPSHOT_OF_WILDCARD, table_snapshot_failed_to_evaluate,
        table_snapshot_invalid_timestamp, table_snapshot_is_null,
    };
}
