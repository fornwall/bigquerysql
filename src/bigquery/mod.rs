pub(crate) mod clauses;
pub(crate) mod ddl_option;
pub(crate) mod deferred_errors;
pub(crate) mod entity;
pub(crate) mod export_service;
pub(crate) mod field_name;
pub(crate) mod file_options;
pub(crate) mod file_uri;
pub(crate) mod index;
pub(crate) mod index_columns;
pub(crate) mod materialized_view_sources;
pub(crate) mod model;
pub(crate) mod model_training;
pub(crate) mod nesting_depth;
pub(crate) mod object_name;
pub(crate) mod option_setting;
pub(crate) mod path;
pub(crate) mod post_resolver;
pub(crate) mod privacy_option;
pub(crate) mod resource;
pub(crate) mod routine_language;
pub(crate) mod script_evaluation;
pub(crate) mod statement_check;
pub(crate) mod statement_type;
pub(crate) mod system_procedure;
pub(crate) mod table_function;
pub(crate) mod table_schema;
pub(crate) mod tables_before_analysis;
pub(crate) mod time_travel;
pub(crate) mod type_name;
pub(crate) mod unicode;
pub(crate) mod with_recursive;

use crate::ascii::AsciiCase as _;
use crate::ast::NotSupported;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;

/// The keywords that BigQuery reserves of those that GoogleSQL leaves to each product to reserve.
pub const RESERVED_KEYWORDS: &[&str] = &["GRAPH_TABLE", "MATCH_RECOGNIZE", "QUALIFY"];

/// The error, without a position, for a call to a builtin function BigQuery names but has not
/// implemented.
pub(crate) fn unimplemented_function(builtin: BuiltinFunction) -> Option<Error> {
    matches!(
        builtin,
        BuiltinFunction::TimestampFromUnixMicros
            | BuiltinFunction::TimestampFromUnixMillis
            | BuiltinFunction::TimestampFromUnixSeconds
    )
    .then(|| {
        invalid!(
            "Function {} is not yet implemented",
            builtin.name().to_upper()
        )
    })
}

pub(crate) fn syntax_error_hint(error: &Error) -> &'static str {
    if error.kind() == crate::ErrorKind::Parse
        && error.message() == "Syntax error: Unexpected \"[\""
    {
        ". If this is a table identifier, escape the name with `, e.g. `table.name` rather than \
         [table.name]."
    } else {
        ""
    }
}

/// The error for the expression, pipe operator, clause or statement at `span` that GoogleSQL calls
/// `name`, which BigQuery refuses wherever it stands.
pub(crate) fn not_supported(name: &str, span: Span) -> Error {
    let message = match name {
        "BracedConstructor"
        | "BracedNewConstructor"
        | "StructBracedConstructor"
        | "UpdateConstructor" => "Braced constructors are not supported",
        "FunctionRefArg" => "Function references are not supported",
        "Lambda" => "Lambda is not supported",
        "ModelArg" => "Model args are not supported",
        "ReplaceFieldsExpression" => "REPLACE_FIELDS() is not supported",
        "SequenceArg" => "Sequence args are not supported",
        "PipeAssert" => "Pipe ASSERT not supported",
        "PipeCreateTable" => "Pipe CREATE TABLE not supported",
        "PipeDescribe" => "Pipe DESCRIBE not supported",
        "PipeExportData" => "Pipe EXPORT DATA not supported",
        "PipeFinish" => "Pipe FINISH not supported",
        "PipeFork" => "Pipe FORK not supported",
        "PipeIf" => "Pipe IF not supported",
        "PipeInsert" => "Pipe INSERT not supported",
        "PipeLog" => "Pipe LOG not supported",
        "PipeRecursiveUnion" => "Pipe RECURSIVE UNION is not supported",
        "PipeStaticDescribe" => "Pipe STATIC_DESCRIBE not supported",
        "PipeTee" => "Pipe TEE not supported",
        "AliasedGroupRows" => "GROUP ROWS is not supported",
        "AliasedQueryModifiers" => "Recursion depth modifier is not supported",
        "CheckConstraint" => "CHECK constraints are not supported",
        "DeleteUsingClause" => "DELETE with USING clause is not supported",
        "GqlDelete" => "Graph DELETE is not supported",
        "GqlInsert" => "Graph INSERT is not supported",
        "GqlRemove" => "Graph REMOVE is not supported",
        "GqlSet" => "Graph SET is not supported",
        "InsertColumnUsingClause" => "USING clause in INSERT column list is not supported",
        "OnConflictClause" => "ON CONFLICT is not supported",
        "ReturningClause" => "THEN RETURN is not supported",
        statement => return invalid!(span, "Statement not supported: {statement}"),
    };
    invalid!(span, "{message}")
}

/// Refuses `clause` if it is written.
pub(crate) fn refuse(clause: Option<&NotSupported>) -> Result<()> {
    clause.map_or(Ok(()), |clause| {
        Err(not_supported(clause.name, clause.span))
    })
}

/// The object types BigQuery accepts in the generic `CREATE`, `ALTER` and `DROP`
/// statements, such as `RESERVATION`, as written in SQL.
pub const GENERIC_ENTITY_TYPES: &[&str] = &entity::ENTITY_TYPES;

/// The nested object types BigQuery accepts in the `ADD`, `ALTER` and `DROP` actions
/// of an `ALTER` statement on a generic object.
pub const GENERIC_SUB_ENTITY_TYPES: &[&str] = &["REPLICA"];
