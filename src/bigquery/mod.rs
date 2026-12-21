pub(crate) mod dataset_name;
pub(crate) mod dcl;
pub(crate) mod ddl_option;
pub(crate) mod ddl_pseudo_column;
pub(crate) mod deferred_errors;
pub(crate) mod entity;
pub(crate) mod field_name;
pub(crate) mod index;
pub(crate) mod materialized_view_sources;
pub(crate) mod model;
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

use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::ast::{AlterKind, Statement, StatementKind};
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
        Error::product_restriction(
            None,
            format!(
                "Function {} is not yet implemented",
                builtin.name().to_upper()
            ),
        )
    })
}

pub(crate) fn syntax_error_hint(error: &Error) -> &'static str {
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

macro_rules! unanalyzed_statements {
    ($($name:literal => $kind:pat $(if $condition:expr)?,)+) => {
        /// The GoogleSQL statement kinds, by parse node name, that parse but that the analyzer
        /// rejects with `Statement not supported`, as BigQuery does.
        pub const UNANALYZED_STATEMENT_KINDS: &[&str] = &[$($name),+];

        pub(crate) fn unanalyzed_statement_error(statement: &Statement) -> Option<Error> {
            let name = match &statement.kind {
                $($kind $(if $condition)? => $name,)+
                _ => return None,
            };
            Some(Error::product_restriction(
                Some(statement.span),
                format!("Statement not supported: {name}"),
            ))
        }
    };
}

unanalyzed_statements! {
    "AbortBatchStatement" => StatementKind::AbortBatch(_),
    "AlterAllRowAccessPoliciesStatement" => StatementKind::AlterAllRowAccessPolicies(_),
    "AlterApproxViewStatement" => StatementKind::Alter(alter) if alter.kind == AlterKind::ApproxView,
    "AlterDatabaseStatement" => StatementKind::Alter(alter) if alter.kind == AlterKind::Database,
    "AlterPrivilegeRestrictionStatement" => StatementKind::AlterPrivilegeRestriction(_),
    "AlterRowAccessPolicyStatement" => StatementKind::AlterRowAccessPolicy(_),
    "AlterSequenceStatement" => StatementKind::Alter(alter) if alter.kind == AlterKind::Sequence,
    "AnalyzeStatement" => StatementKind::Analyze(_),
    "CloneDataStatement" => StatementKind::CloneData(_),
    "CreateConstantStatement" => StatementKind::CreateConstant(_),
    "CreateDatabaseStatement" => StatementKind::CreateDatabase(_),
    "CreateLiveTableStatement" => StatementKind::CreateLiveTable(_),
    "CreatePrivilegeRestrictionStatement" => StatementKind::CreatePrivilegeRestriction(_),
    "CreatePropertyGraphTypeStatement" => StatementKind::CreatePropertyGraphType(_),
    "CreateSequenceStatement" => StatementKind::CreateSequence(_),
    "CreateSnapshotStatement" => StatementKind::CreateSnapshot(_),
    "DefineTableStatement" => StatementKind::DefineTable(_),
    "DescribeStatement" => StatementKind::Describe(_),
    "DropPrivilegeRestrictionStatement" => StatementKind::DropPrivilegeRestriction(_),
    "ExplainStatement" => StatementKind::Explain(_),
    "ImportStatement" => StatementKind::Import(_),
    "ModuleStatement" => StatementKind::Module(_),
    "ParameterAssignment" => StatementKind::ParameterAssignment(_),
    "RenameStatement" => StatementKind::Rename(_),
    "RunBatchStatement" => StatementKind::RunBatch(_),
    "SetTransactionStatement" => StatementKind::SetTransaction(_),
    "ShowStatement" => StatementKind::Show(_),
    "StartBatchStatement" => StatementKind::StartBatch(_),
}

/// Whether the analyzer resolves statements of the GoogleSQL parse node kind
/// `upstream_node_kind`, such as `QueryStatement`; see
/// [`UNANALYZED_STATEMENT_KINDS`].
pub fn analyzes_statement_kind(upstream_node_kind: &str) -> bool {
    !UNANALYZED_STATEMENT_KINDS.contains(&upstream_node_kind)
}

/// Whether a procedure's resolved options set `strict_mode` to `FALSE`, in which case
/// BigQuery does not check the body's statements when the procedure is created.
pub fn procedure_strict_mode_is_off(options: &[r::ResolvedOption]) -> bool {
    options.iter().any(|option| {
        option.name == "strict_mode"
            && matches!(
                &option.value,
                r::Expr::Literal {
                    value: r::Value::Bool(false),
                    ..
                }
            )
    })
}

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
