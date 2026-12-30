//! What BigQuery checks around analysis when it runs a request, for programs that execute SQL,
//! such as the [smallquery](https://github.com/fornwall/smallquery) emulator.
//!
//! The crate root analyzes SQL as the BigQuery language defines it. A program that also runs
//! requests needs the rules BigQuery applies around that analysis, with the exact messages it
//! returns: what it evaluates in a request and looks up before analyzing it, how it
//! [analyzes again](stored_body) the stored query of a view and the body of a routine when a
//! statement reads them, which statement type a job reports, and how [scripts](script),
//! [system variables](system_variable) and the [names and settings](resource) of datasets and
//! tables behave. None of it is needed to parse or analyze SQL.

use crate::analyzer::{self, Request};
use crate::ast::{self, visit::Node};
use crate::{Analysis, AnalyzeOptions, Catalog, Result};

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

/// Checks what BigQuery checks before it finds the dataset of the table, view, function or model
/// that a statement creates or changes: what [`evaluate_before_routing`] evaluates and the clauses
/// that it refuses, and for a function also the tables that it reads.
pub fn check_before_target_dataset(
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
    .check_before_target_dataset()
}

/// The tables that a statement names: those that its queries read, and those that it writes, copies,
/// indexes, protects or references by a key, or whose columns or keys it changes. BigQuery finds
/// them before it analyzes the statement, and names them in the job also if the analysis fails.
pub fn tables_named_by(
    statement: &ast::Statement,
) -> Vec<ast::catalog_paths::CatalogTablePath<'_>> {
    crate::bigquery::tables_before_analysis::tables_named_by(statement)
}

/// Evaluates the `FOR SYSTEM_TIME AS OF` snapshot times in a statement or expression through
/// [`Catalog::read_table_snapshot`], as BigQuery does before it resolves the tables that `node`
/// names.
pub fn read_snapshot_times(
    node: Node<'_>,
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::request::read_snapshot_times(node, sql, catalog, options)
}

/// Checks the names of the columns that a query or `EXPORT DATA` returns as a dry run does, which
/// refuses a slash in them. The query itself returns such a column when it runs.
pub fn check_dry_run_names(statement: &crate::resolved::Statement) -> Result<()> {
    crate::bigquery::post_resolver::result_name_with_slash(statement)
}

/// Whether BigQuery rejects an `ALTER` statement before it checks any name in it: for an action
/// that it does not support for the kind of object, such as `ALTER VIEW ... ADD COLUMN`, or for
/// `ALTER TABLE IF EXISTS` with a change of the schema or of a constraint. A program that checks
/// names before analysis leaves such a statement to the analysis.
pub fn rejects_alter_before_names(statement: &ast::Statement) -> bool {
    match &statement.kind {
        ast::StatementKind::Alter(alter) => analyzer::alter::statement_error(alter).is_some(),
        _ => false,
    }
}

/// Stored bodies: the queries of views and the statements of routines that a statement reads,
/// which BigQuery analyzes again when they are read, and the errors a
/// reading statement reports for them.
pub mod stored_body {
    use crate::analyzer::{self, Request};
    use crate::ast::StatementKind;
    use crate::{Analysis, AnalyzeOptions, Catalog, Result};

    pub use crate::bigquery::materialized_view_sources::{
        MAX_NESTING_DEPTH, TOO_MANY_NESTED_STORED_BODIES,
    };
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

    pub use crate::analyzer::procedure_options::check_script_step;
    pub use crate::bigquery::nesting_depth::{procedure_type_error, variable_type_error};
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

/// The paths by which a statement names tables and other objects, and the errors for a name that
/// no object can have. [`analyze_request`] and [`crate::analyze`] report these errors; a program
/// that looks up a statement's objects before it analyzes the statement checks their names first.
pub mod object_name {
    pub use crate::bigquery::object_name::{
        ObjectKind, ObjectPath, PathRole, job_id_error, name_error, object_paths, project_id_error,
        qualifier_error, table_id_error, target_error, target_path,
    };
}

/// Which columns a search or vector index takes. Analysis checks those of a statement that creates
/// one; a program that changes a table with an index checks the new columns.
pub mod index_columns {
    pub use crate::bigquery::index_columns::{
        NO_COLUMN_TO_INDEX, holds_a_type_to_index, holds_a_vector, refused_column,
    };
}

/// System variables such as `@@time_zone`: their types, which are writable, and how
/// assignments to them are validated.
pub mod system_variable {
    pub use crate::system_variable::{SystemVariable, assignment_target, lookup};
}

/// The names and settings of locations, datasets, tables and columns, as DDL statements and the
/// REST API check them, with the texts of the errors that a program finds itself.
pub mod resource {
    pub use crate::bigquery::field_name::{
        name_with_slash, published_column_name, published_field_names, reserved_column_name_error,
        reserved_field_name_error, stored_field_name_error,
    };
    pub use crate::bigquery::path::{
        SESSION_NOT_ALLOWED, SessionPath, session_path, temporary_table_name,
    };
    pub use crate::bigquery::resource::{validate_default_kms_key_name, validate_labels};
    pub use crate::bigquery::table_schema::{
        ForeignKeyColumn, allocate_derived_names, clusters_by, derived_name_index,
        foreign_key_types, key_columns, repeated_clustering_field, too_many_clustering_fields,
        validate_constraint_name, validate_range_partitions, value_out_of_precision,
        value_over_maximum_length,
    };
    pub use crate::bigquery::time_travel::{
        table_snapshot_failed_to_evaluate, table_snapshot_invalid_timestamp, table_snapshot_is_null,
    };
    pub use crate::system_variable::canonical_location;
}
