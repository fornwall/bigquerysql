//! What BigQuery checks around analysis when it runs a request, for programs that execute SQL,
//! such as the [smallquery](https://github.com/fornwall/smallquery) emulator.
//!
//! The crate root analyzes SQL as the BigQuery language defines it. A program that also runs
//! requests needs the rules BigQuery applies around that analysis, with the exact messages it
//! returns: what it evaluates in a request and looks up before analyzing it, how
//! it [analyzes again](stored_body) the stored query of a view and the body of a routine when a
//! statement reads them, which statement type a job reports, how [scripts](script),
//! [sessions](session), [system variables](system_variable), [locations](location) and
//! [datasets and tables](resource) behave, and the [messages](message) of errors an executor
//! detects itself. None of it is needed to parse or analyze SQL.

use crate::analyzer::{self, Request};
use crate::{Analysis, AnalyzeOptions, Catalog, Error, Result, ast};

pub use crate::analyzer::tvf::relation_schema_text;
pub use crate::bigquery::statement_type::{StatementCategory, StatementType};
pub use crate::script::request_statement_type;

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
    Request {
        statement,
        sql,
        catalog,
        options,
    }
    .analyze()
}

/// Evaluates what BigQuery evaluates in a request before it decides where to run it: the
/// statement's snapshot times and encryption keys, through the catalog's hooks.
pub fn evaluate_before_routing(
    statement: &ast::Statement,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    Request {
        statement,
        sql,
        catalog,
        options,
    }
    .evaluate_before_routing()
    .map(drop)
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
    Request {
        statement,
        sql,
        catalog,
        options,
    }
    .read_snapshot_times()
}

/// Evaluates the snapshot times in an expression, as [`read_snapshot_times`] does in a
/// statement.
pub fn read_expression_snapshot_times(
    expression: &ast::Expr,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::request::read_expression_snapshot_times(expression, sql, catalog, options)
}

/// The error BigQuery reports for an `ALTER` statement before it checks any name in it: an action
/// that it does not support for the kind of object, such as `ALTER VIEW ... ADD COLUMN`, or
/// `ALTER TABLE IF EXISTS` with a change of the schema or of a constraint. A program that checks
/// names before analysis checks this first.
pub fn alter_statement_error(statement: &ast::Statement, sql: &str) -> Option<Error> {
    let ast::StatementKind::Alter(alter) = &statement.kind else {
        return None;
    };
    analyzer::alter::statement_error(alter).map(|error| error.with_source(sql))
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

/// Stored bodies: the queries of views and the statements of routines that a statement reads,
/// which BigQuery analyzes again when they are read, and the errors a
/// reading statement reports for them.
pub mod stored_body {
    use crate::analyzer::{self, Request};
    use crate::ast::StatementKind;
    use crate::{Analysis, AnalyzeOptions, Catalog, Result};

    pub use crate::bigquery::materialized_view_sources::MAX_NESTING_DEPTH;
    pub use crate::error::stored_body::{
        function_error, names_the_body, positioned_in_script, table_function_error,
        too_deeply_nested, unpositioned_in_script, view_error,
    };

    /// Analyzes the stored `CREATE` statement of a function or table function as a call reads it:
    /// what the statement names first, then its body. Its options, which were evaluated when it
    /// ran, are left out.
    ///
    /// The calling thread must provide [`crate::REQUIRED_STACK_SIZE`] bytes of stack.
    pub fn analyze_routine(
        sql: &str,
        catalog: &dyn Catalog,
        options: &AnalyzeOptions,
    ) -> Result<Analysis> {
        let mut statement = crate::parse(sql)?;
        match &mut statement.kind {
            StatementKind::CreateFunction(create) => create.options = None,
            StatementKind::CreateTableFunction(create) => create.options = None,
            _ => {}
        }
        Request {
            statement: &statement,
            sql,
            catalog,
            options,
        }
        .look_up_routine_reads()?;
        analyzer::analyze(&statement, sql, catalog, options)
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

    pub use crate::bigquery::procedure_strict_mode_is_off;
    pub use crate::bigquery::script_evaluation::{ExpressionEvaluation, expression_evaluation};
    pub use crate::bigquery::statement_check::{StatementCheck, statement_check};
    pub use crate::script::{
        declares_temporary_function, query_after_temporary_functions,
        unsupported_dynamic_statement, validate,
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
    pub fn analyze_variable_type(ty: &ast::Type, sql: &str) -> Result<AnalyzedType> {
        analyzer::types::resolve_variable_type(ty, sql).map_err(|error| error.with_source(sql))
    }
}

/// Sessions: how paths name the `_SESSION` dataset that holds a session's temporary tables.
pub mod session {
    pub use crate::bigquery::temporary_table::{SessionPath, session_path, temporary_table_name};
}

/// System variables such as `@@time_zone`: their types, which are writable, and how
/// assignments to them are validated.
pub mod system_variable {
    pub use crate::system_variable::{SystemVariable, assignment_target, lookup};
}

/// BigQuery locations: their canonical spellings, the default for datasets, and the location a
/// script selects.
pub mod location {
    pub use crate::bigquery::resource::DEFAULT_DATASET_LOCATION;
    pub use crate::system_variable::{
        canonical_location, canonical_or_given_location, initial_script_location,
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
        KmsKeyNameScope, derived_name_index, validate_constraint_name, validate_kms_key_name,
        validate_labels, validate_range_partitions,
    };
    pub use crate::bigquery::table_schema::{
        ConstraintError, QueryClusteringError, SchemaColumn, allocate_derived_names,
        repeated_clustering_field, too_many_clustering_fields, validate_clustering,
        validate_constraints, validate_foreign_key_target, validate_query_clustering,
    };
}

/// The exact texts of errors BigQuery returns for conditions an executor detects itself,
/// such as writing to a table snapshot or a value longer than its column allows.
pub mod message {
    pub use crate::bigquery::materialized_view_sources::TOO_MANY_NESTED_STORED_BODIES;
    pub use crate::bigquery::option_setting::{
        PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, invalid_option_value, option_evaluation_failed,
        options_for_field,
    };
    pub use crate::bigquery::resource::provided_schema_mismatch;
    pub use crate::bigquery::table_schema::{
        CLUSTERING_WITHOUT_FIELDS, snapshot_is_immutable, value_over_maximum_length,
    };
    pub use crate::bigquery::temporary_table::SESSION_NOT_ALLOWED;
    pub use crate::bigquery::time_travel::{
        TABLE_SNAPSHOT_OF_WILDCARD, table_snapshot_failed_to_evaluate,
        table_snapshot_invalid_timestamp, table_snapshot_is_null,
    };
}
