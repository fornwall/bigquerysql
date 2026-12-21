use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
pub(crate) mod data_movement;
pub(crate) mod dcl;
pub(crate) mod ddl_option;
pub(crate) mod ddl_pseudo_column;
pub(crate) mod deferred_errors;
pub(crate) mod drop;
pub(crate) mod entity;
pub(crate) mod field_name;
pub(crate) mod index;
pub(crate) mod materialized_view_sources;
pub(crate) mod model;
pub(crate) mod namespace;
pub(crate) mod option_setting;
pub(crate) mod post_resolver;
pub(crate) mod privacy_option;
pub(crate) mod procedure;
pub(crate) mod resource;
pub(crate) mod routine_language;
pub(crate) mod script_evaluation;
pub(crate) mod statement_type;
pub(crate) mod system_procedure;
pub(crate) mod table_schema;
pub(crate) mod tables_before_analysis;
pub(crate) mod temporary_table;
pub(crate) mod time_travel;
pub(crate) mod type_name;
pub(crate) mod unicode;
pub(crate) mod with_recursive;

use crate::lexer::keyword::{self, RESERVABLE_KEYWORDS};
use std::borrow::Cow;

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
pub(crate) fn unimplemented_function(
    builtin: crate::function::BuiltinFunction,
) -> Option<crate::error::Error> {
    use crate::function::BuiltinFunction;
    matches!(
        builtin,
        BuiltinFunction::TimestampFromUnixMicros
            | BuiltinFunction::TimestampFromUnixMillis
            | BuiltinFunction::TimestampFromUnixSeconds
    )
    .then(|| {
        crate::error::Error::product_restriction(
            None,
            format!(
                "Function {} is not yet implemented",
                builtin.name().to_upper()
            ),
        )
    })
}

pub(crate) fn syntax_error_hint(error: &crate::error::Error) -> &'static str {
    if error.kind() == crate::ErrorKind::Parse
        && error.message() == "Syntax error: Unexpected \"[\""
    {
        ". If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name]."
    } else {
        ""
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DdlVerb {
    Create,
    Alter,
    Drop,
}

/// How BigQuery rejects a DDL verb on an object type: with the statement's position, or
/// without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VerbRejection {
    Positioned(Cow<'static, str>),
    Unpositioned(Cow<'static, str>),
}

impl DdlVerb {
    pub(crate) const fn written(self) -> &'static str {
        match self {
            DdlVerb::Create => "CREATE",
            DdlVerb::Alter => "ALTER",
            DdlVerb::Drop => "DROP",
        }
    }
}

/// The object types BigQuery accepts in the generic `CREATE`, `ALTER` and `DROP`
/// statements, such as `RESERVATION`, as written in SQL.
pub const GENERIC_ENTITY_TYPES: &[&str] = &entity::Entity::WRITTEN;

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

/// The GoogleSQL statement kinds, by parse node name, that parse but that the analyzer
/// rejects with `Statement not supported`, as BigQuery does.
pub const UNANALYZED_STATEMENT_KINDS: &[&str] = &[
    "AbortBatchStatement",
    "AlterAllRowAccessPoliciesStatement",
    "AlterApproxViewStatement",
    "AlterDatabaseStatement",
    "AlterPrivilegeRestrictionStatement",
    "AlterRowAccessPolicyStatement",
    "AlterSequenceStatement",
    "AnalyzeStatement",
    "CloneDataStatement",
    "CreateConstantStatement",
    "CreateDatabaseStatement",
    "CreateLiveTableStatement",
    "CreatePrivilegeRestrictionStatement",
    "CreatePropertyGraphTypeStatement",
    "CreateSequenceStatement",
    "CreateSnapshotStatement",
    "DefineTableStatement",
    "DescribeStatement",
    "DropPrivilegeRestrictionStatement",
    "ExplainStatement",
    "ImportStatement",
    "ModuleStatement",
    "ParameterAssignment",
    "RenameStatement",
    "RunBatchStatement",
    "SetTransactionStatement",
    "ShowStatement",
    "StartBatchStatement",
];

/// Whether the analyzer resolves statements of the GoogleSQL parse node kind
/// `upstream_node_kind`, such as `QueryStatement`; see
/// [`UNANALYZED_STATEMENT_KINDS`].
pub fn analyzes_statement_kind(upstream_node_kind: &str) -> bool {
    !UNANALYZED_STATEMENT_KINDS.contains(&upstream_node_kind)
}

pub(crate) fn unanalyzed_statement_rejection(
    kind: &crate::ast::StatementKind,
    span: crate::error::Span,
) -> Option<crate::error::Error> {
    let name = match kind {
        crate::ast::StatementKind::Alter(a) => a.kind.node_name(),
        crate::ast::StatementKind::AlterAllRowAccessPolicies(_) => {
            "AlterAllRowAccessPoliciesStatement"
        }
        crate::ast::StatementKind::AlterRowAccessPolicy(_) => "AlterRowAccessPolicyStatement",
        crate::ast::StatementKind::CreateSnapshot(_) => "CreateSnapshotStatement",
        crate::ast::StatementKind::CreateLiveTable(_) => "CreateLiveTableStatement",
        crate::ast::StatementKind::CreatePropertyGraphType(_) => "CreatePropertyGraphTypeStatement",
        crate::ast::StatementKind::Import(_) => "ImportStatement",
        crate::ast::StatementKind::Module(_) => "ModuleStatement",
        crate::ast::StatementKind::ParameterAssignment(_) => "ParameterAssignment",
        crate::ast::StatementKind::AbortBatch(_) => "AbortBatchStatement",
        crate::ast::StatementKind::AlterPrivilegeRestriction(_) => {
            "AlterPrivilegeRestrictionStatement"
        }
        crate::ast::StatementKind::Analyze(_) => "AnalyzeStatement",
        crate::ast::StatementKind::CloneData(_) => "CloneDataStatement",
        crate::ast::StatementKind::CreateConstant(_) => "CreateConstantStatement",
        crate::ast::StatementKind::CreateDatabase(_) => "CreateDatabaseStatement",
        crate::ast::StatementKind::CreatePrivilegeRestriction(_) => {
            "CreatePrivilegeRestrictionStatement"
        }
        crate::ast::StatementKind::CreateSequence(_) => "CreateSequenceStatement",
        crate::ast::StatementKind::DefineTable(_) => "DefineTableStatement",
        crate::ast::StatementKind::Describe(_) => "DescribeStatement",
        crate::ast::StatementKind::DropPrivilegeRestriction(_) => {
            "DropPrivilegeRestrictionStatement"
        }
        crate::ast::StatementKind::Explain(_) => "ExplainStatement",
        crate::ast::StatementKind::Rename(_) => "RenameStatement",
        crate::ast::StatementKind::RunBatch(_) => "RunBatchStatement",
        crate::ast::StatementKind::SetTransaction(_) => "SetTransactionStatement",
        crate::ast::StatementKind::Show(_) => "ShowStatement",
        crate::ast::StatementKind::StartBatch(_) => "StartBatchStatement",
        _ => return None,
    };
    if analyzes_statement_kind(name) {
        return None;
    }
    Some(crate::error::Error::product_restriction(
        Some(span),
        format!("Statement not supported: {name}"),
    ))
}

pub(crate) const INVALID_SELECT_WITH_MODE: &str = "Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, \
     AGGREGATION_THRESHOLD but got: ";

pub(crate) const CREATE_APPROX_VIEW_IS_NOT_SUPPORTED: &str = "CREATE APPROX VIEW is not supported";

pub(crate) const SIMPLE_PATH_MODE_IS_NOT_SUPPORTED: &str = "SIMPLE path mode not supported";

pub(crate) const CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED: &str =
    "CREATE TEMP EXTERNAL TABLE is not supported";

/// BigQuery's rejection of a `BEGIN` statement that writes any transaction mode, at the statement.
pub(crate) const TRANSACTION_MODES_ARE_NOT_SUPPORTED: &str = "Transaction modes are not supported.";

pub(crate) const CREATE_TEMP_PROCEDURE_IS_NOT_SUPPORTED: &str =
    "CREATE TEMP PROCEDURE is not supported";

/// BigQuery's rejection of a temporary scalar or aggregate function whose name holds a period,
/// between path parts or inside a quoted name, before anything else about the statement.
pub(crate) const TEMPORARY_FUNCTION_NAME_CONTAINS_A_PERIOD: &str =
    "Temporary function name contains a period, which is not allowed";

pub(crate) const ANY_TYPE_PROCEDURE_PARAMETER_NEEDS_LOOSE_STRICT_MODE: &str =
    "ANY TYPE parameter can only be used with procedure having OPTIONS(strict_mode=false): ";

/// Whether a procedure's resolved options set `strict_mode` to `FALSE`, in which case
/// BigQuery does not check the body's statements when the procedure is created.
pub fn procedure_strict_mode_is_off(options: &[crate::resolved::ResolvedOption]) -> bool {
    options.iter().any(|option| {
        option.name == "strict_mode"
            && matches!(
                &option.value,
                crate::resolved::Expr::Literal {
                    value: crate::resolved::Value::Bool(false),
                    ..
                }
            )
    })
}

pub(crate) const TEMP_AGGREGATE_FUNCTION_TEMPLATE_ARGUMENT: &str =
    "User defined aggregate function does not support template argument";

pub(crate) const AGGREGATE_FUNCTION_ANY_TYPE_ARGUMENT: &str =
    "ANY TYPE arguments are not supported for aggregate functions";

pub(crate) const TRUNCATE_TABLE_WITH_WHERE_IS_NOT_SUPPORTED: &str =
    "TRUNCATE TABLE with WHERE clause is not supported.";

/// The measure type rewriter's rejections of query shapes it cannot rewrite, which BigQuery
/// raises without a position once a statement calls AGG.
pub(crate) const MEASURE_TYPE_REWRITER_REJECTIONS: [&str; 5] = [
    "Measure type rewriter expects argument to AGG function to be a direct column reference or \
     a struct field access resolving to measure, or a row field access resolving to measure",
    "Measure type rewriter does not support aggregating measures in a MATCH_RECOGNIZE scan",
    "Measure type rewriter does not support WITH expressions emitting a measure type",
    "Measure type rewriter does not support WITH scans emitting duplicate measure columns",
    "Measure type rewriter does not support scalar subqueries that emit measure columns",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservable_keywords_keep_their_upstream_class_and_bigquery_policy() {
        let cases = [
            ("align", false),
            ("graph_table", true),
            ("match_recognize", true),
            ("per", false),
            ("qualify", true),
        ];
        assert_eq!(
            reservable_keyword_names(),
            cases.map(|(word, _)| word),
            "every reservable keyword needs a policy expectation"
        );
        for (word, reserved) in cases {
            assert_eq!(reserves_keyword(word), reserved, "{word}");
            for spelling in [word.to_owned(), word.to_ascii_uppercase()] {
                let found = keyword::lookup(spelling.as_bytes()).unwrap();
                assert_eq!(found.as_str(), word.to_ascii_uppercase());
                assert_eq!(found.is_reserved(), reserved, "{spelling}");
            }
        }
        for word in ["select", "value", "QUALIFY", "qualifyy", ""] {
            assert!(!reserves_keyword(word), "{word}");
        }
    }
}
