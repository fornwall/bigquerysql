//! The rules BigQuery applies around analysis when it runs a request, for programs that execute SQL
//! such as [smallquery](https://github.com/fornwall/smallquery).

use crate::{analyzer, ast};

pub use crate::analyzer::request::{Request, read_snapshot_times};
pub use crate::analyzer::tvf::relation_schema_text;
pub use crate::bigquery::post_resolver::check_dry_run_names;
pub use crate::bigquery::statement_type::{StatementCategory, StatementType};
pub use crate::bigquery::tables_before_analysis::tables_named_by;
pub use crate::script::analysis::analyze_script;
pub use crate::script::request_statement_type;

/// Whether BigQuery rejects an `ALTER` before it checks any name in it, for its action or for an
/// `ALTER TABLE IF EXISTS` of the schema or a constraint. The analysis reports the error.
pub fn rejects_alter_before_names(statement: &ast::Statement) -> bool {
    match &statement.kind {
        ast::StatementKind::Alter(alter) => analyzer::alter::statement_error(alter).is_some(),
        _ => false,
    }
}

/// The stored queries of views and statements of routines, which statements that read them analyze
/// again.
pub mod stored_body {
    use super::Request;
    use crate::ast::StatementKind;
    use crate::{Analysis, AnalyzeOptions, Catalog, Result, analyze_parsed};

    pub use crate::bigquery::materialized_view_sources::{
        MAX_NESTING_DEPTH, TOO_MANY_NESTED_STORED_BODIES,
    };
    pub use crate::error::stored_body::{
        function_error, names_the_body, positioned_in_script, table_function_error,
        too_deeply_nested, unpositioned_in_script, view_error,
    };

    /// Analyzes the stored `CREATE` of a function or table function as a call reads it: what it
    /// names first, then its body, without its options, which were evaluated when it ran.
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
        Request::new(&statement, sql, catalog, options).look_up_routine_reads()?;
        analyze_parsed(&statement, sql, catalog, options)
    }
}

/// The checks of a script before it runs, and the rules for its steps.
pub mod script {
    pub use crate::analyzer::ddl::procedure::check_script_step;
    pub use crate::bigquery::nesting_depth::procedure_type_error;
    pub use crate::bigquery::script_evaluation::{ExpressionEvaluation, expression_evaluation};
    pub use crate::script::dynamic::dynamic_statement;
    pub use crate::script::steps::{
        StepAnalyzer, StepContext, StepEvaluator, analyze_procedure_body, analyze_steps,
        assign_variables, drops_temporary_function, remove_temporary_function,
    };
    pub use crate::script::{declares_temporary_function, lone_statement, validate};
}

/// The paths by which a statement names objects, and the errors for a name that no object can have,
/// for a program that looks up a statement's objects before it analyzes the statement.
pub mod object_name {
    pub use crate::bigquery::object_name::{
        ObjectKind, ObjectPath, PathRole, job_id_error, name_error, object_paths, project_id_error,
        qualifier_error, reads_session_table, table_id_error, target_error, target_path,
    };
}

/// Which columns a search or vector index takes, for a program that changes an indexed table.
pub mod index_columns {
    pub use crate::bigquery::index_columns::{
        NO_COLUMN_TO_INDEX, holds_a_type_to_index, holds_a_vector, refused_column,
    };
}

/// System variables such as `@@time_zone`: their types, and how assignments are validated.
pub mod system_variable {
    pub use crate::system_variable::{SystemVariable, assignment_target, lookup};
}

/// The names and settings of locations, datasets, tables and columns, with the texts of the errors.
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
