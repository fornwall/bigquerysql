pub(crate) mod clauses;
pub(crate) mod dcl;
pub(crate) mod ddl_option;
pub(crate) mod ddl_pseudo_column;
pub(crate) mod deferred_errors;
pub(crate) mod entity;
pub(crate) mod field_name;
pub(crate) mod file_options;
pub(crate) mod index;
pub(crate) mod materialized_view_sources;
pub(crate) mod model;
pub(crate) mod nesting_depth;
pub(crate) mod object_name;
pub(crate) mod option_setting;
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
pub(crate) mod temporary_table;
pub(crate) mod time_travel;
pub(crate) mod type_name;
pub(crate) mod unicode;
pub(crate) mod with_recursive;

use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::ast::NotSupportedStatement;
use crate::error::Error;
use crate::function::BuiltinFunction;
use crate::lexer::keyword::{self, RESERVABLE_KEYWORDS};
use crate::resolved as r;

/// Whether BigQuery reserves `lower`, a lower-case keyword that GoogleSQL leaves to
/// each product to reserve: BigQuery reserves `GRAPH_TABLE`, `MATCH_RECOGNIZE` and
/// `QUALIFY`.
pub const fn reserves_keyword(lower: &str) -> bool {
    keyword::str_eq(lower, "graph_table")
        || keyword::str_eq(lower, "match_recognize")
        || keyword::str_eq(lower, "qualify")
}

/// The lower-case keywords GoogleSQL lets a product choose to reserve; see
/// [`reserves_keyword`] for BigQuery's choice.
pub fn reservable_keyword_names() -> &'static [&'static str] {
    RESERVABLE_KEYWORDS
}

/// The pieces between the dots of a resolved name path's identifiers.
pub(crate) fn name_parts(name_path: &[String]) -> Vec<&str> {
    temporary_table::dotted_pieces(name_path.iter().map(String::as_str)).collect()
}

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

pub(crate) fn statement_not_supported(statement: &NotSupportedStatement) -> Error {
    invalid!(
        statement.span,
        "Statement not supported: {}",
        statement.name
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DdlVerb {
    Create,
    Alter,
    Drop,
}

impl DdlVerb {
    pub(crate) const fn sql(self) -> &'static str {
        match self {
            DdlVerb::Create => "CREATE",
            DdlVerb::Alter => "ALTER",
            DdlVerb::Drop => "DROP",
        }
    }
}

/// The object types BigQuery accepts in the generic `CREATE`, `ALTER` and `DROP`
/// statements, such as `RESERVATION`, as written in SQL.
pub const GENERIC_ENTITY_TYPES: &[&str] = &entity::ENTITY_TYPES;

/// The nested object types BigQuery accepts in the `ADD`, `ALTER` and `DROP` actions
/// of an `ALTER` statement on a generic object.
pub const GENERIC_SUB_ENTITY_TYPES: &[&str] = &["REPLICA"];

/// Whether `name` is one of [`GENERIC_ENTITY_TYPES`], ignoring case.
pub fn supports_generic_entity_type(name: &str) -> bool {
    entity::Entity::of(name).is_some()
}

pub(crate) fn supports_generic_sub_entity_type(name: &str) -> bool {
    GENERIC_SUB_ENTITY_TYPES
        .iter()
        .any(|known| name.eq_ignore_case(known))
}

/// Whether a procedure's resolved options set `strict_mode` to `FALSE`, in which case
/// BigQuery does not check the body's statements when the procedure is created.
pub fn procedure_strict_mode_is_off(options: &[r::ResolvedOption]) -> bool {
    options.iter().any(|option| {
        option.name == "strict_mode" && option.value.as_literal() == Some(&r::Value::Bool(false))
    })
}
