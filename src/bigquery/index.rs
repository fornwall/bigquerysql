use crate::ast::IndexType;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::{DdlVerb, VerbRejection};
use crate::resolved as r;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CreateClause {
    OrReplace,
    Unique,
    Storing,
}

impl IndexType {
    pub(crate) const fn written(self) -> &'static str {
        match self {
            IndexType::Default => "INDEX",
            IndexType::Search => "SEARCH INDEX",
            IndexType::Vector => "VECTOR INDEX",
            IndexType::Ai => "AI INDEX",
        }
    }

    fn creating(self) -> Option<&'static str> {
        match self {
            IndexType::Search => Some("search index"),
            IndexType::Vector => Some("vector index"),
            IndexType::Default | IndexType::Ai => None,
        }
    }

    pub(crate) const fn resolves_to(self) -> Option<r::IndexType> {
        match self {
            IndexType::Search => Some(r::IndexType::Search),
            IndexType::Vector => Some(r::IndexType::Vector),
            IndexType::Default | IndexType::Ai => None,
        }
    }

    pub(crate) const fn verb_rejection(self, verb: DdlVerb) -> Option<VerbRejection> {
        match (self, verb) {
            (IndexType::Default, DdlVerb::Create) => Some(VerbRejection::Positioned(
                Cow::Borrowed("CREATE INDEX is not supported"),
            )),
            (IndexType::Ai, DdlVerb::Create) => Some(VerbRejection::Unpositioned(Cow::Borrowed(
                "CREATE AI INDEX is not supported",
            ))),
            (IndexType::Ai, DdlVerb::Drop) => Some(VerbRejection::Unpositioned(Cow::Borrowed(
                "DROP AI INDEX is not supported",
            ))),
            (IndexType::Ai, DdlVerb::Alter) => Some(VerbRejection::Unpositioned(Cow::Borrowed(
                "Unsupported index type in ALTER INDEX statement: 3",
            ))),
            (IndexType::Default, DdlVerb::Alter | DdlVerb::Drop)
            | (IndexType::Search | IndexType::Vector, _) => None,
        }
    }

    const fn rejects_clause(self, clause: CreateClause) -> bool {
        match (self, clause) {
            (IndexType::Search, _) => true,
            (IndexType::Vector, CreateClause::Unique) => true,
            (IndexType::Vector, CreateClause::OrReplace | CreateClause::Storing) => false,
            (IndexType::Default | IndexType::Ai, _) => false,
        }
    }

    pub(crate) const fn options_precede_the_catalog(self) -> bool {
        matches!(self, IndexType::Vector)
    }

    pub(crate) const fn option_target(self) -> Option<OptionTarget> {
        match self {
            IndexType::Search => Some(OptionTarget::SearchIndex),
            IndexType::Vector => Some(OptionTarget::VectorIndex),
            IndexType::Default | IndexType::Ai => None,
        }
    }

    pub(crate) const fn indexes_exactly_one_column(self) -> bool {
        matches!(self, IndexType::Vector)
    }

    pub(crate) const fn indexes_all_columns(self) -> bool {
        matches!(self, IndexType::Search)
    }

    pub(crate) fn missing_on_clause(self, verb: DdlVerb) -> String {
        format!(
            "{} {} statement must have the ON <table> clause.",
            verb.written(),
            self.written()
        )
    }

    pub(crate) fn dropped_index_is_not_a_path(self) -> String {
        format!(
            "The DROP {} statement requires an index name, not a path",
            self.written()
        )
    }

    pub(crate) fn alter_action_rejection(self, written: &str) -> String {
        match written {
            "SET AS" => format!("ALTER {} SET AS is not supported", self.written()),
            _ => format!("{written} not supported in ALTER {}", self.written()),
        }
    }

    pub(crate) fn one_column_only(self) -> String {
        format!(
            " One and only one column is required to be indexed when creating {}",
            self.creating().unwrap_or_else(|| self.written())
        )
    }

    pub(crate) fn key_expression_modifier(self, modifier: KeyModifier) -> String {
        format!(
            "Key expression with {} option for CREATE {} is not allowed",
            modifier.written(),
            self.written()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyModifier {
    Direction,
    NullOrder,
}

impl KeyModifier {
    const fn written(self) -> &'static str {
        match self {
            KeyModifier::Direction => "ASC or DESC",
            KeyModifier::NullOrder => "NULL order",
        }
    }
}

impl CreateClause {
    const fn written(self) -> &'static str {
        match self {
            CreateClause::OrReplace => "OR REPLACE clause",
            CreateClause::Unique => "UNIQUE",
            CreateClause::Storing => "STORING clause",
        }
    }
}

pub(crate) fn create_clause_rejection(kind: IndexType, clause: CreateClause) -> Option<String> {
    let creating = kind.creating()?;
    kind.rejects_clause(clause).then(|| {
        format!(
            " {} is not supported when creating {creating}",
            clause.written()
        )
    })
}

pub(crate) const NON_PATH_KEY_EXPRESSION: &str =
    "Non-path index key expression for CREATE INDEX is not supported yet";
pub(crate) const VECTOR_OPTIONS_CANNOT_BE_EMPTY: &str = "Vector Index options cannot be empty.";
pub(crate) const VECTOR_INDEX_TYPE_IS_REQUIRED: &str = "Index type is required.";
pub(crate) const VECTOR_INDEX_TYPE: &str = "index_type";

pub(crate) fn repeated_column(index_name: &str, column: &str) -> String {
    format!("Column {column} found multiple times in {index_name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_kinds_bigquery_analyzes_resolve() {
        for kind in [
            IndexType::Default,
            IndexType::Search,
            IndexType::Vector,
            IndexType::Ai,
        ] {
            assert_eq!(
                kind.resolves_to().is_some(),
                kind.verb_rejection(DdlVerb::Create).is_none(),
                "{} disagrees about whether CREATE reaches a resolved tree",
                kind.written()
            );
            assert_eq!(
                kind.resolves_to().is_some(),
                kind.option_target().is_some(),
                "{} disagrees about whether its option names are measured",
                kind.written()
            );
        }
    }

    #[test]
    fn a_create_clause_rejection_keeps_bigquerys_leading_space() {
        assert_eq!(
            create_clause_rejection(IndexType::Search, CreateClause::OrReplace).as_deref(),
            Some(" OR REPLACE clause is not supported when creating search index")
        );
        assert_eq!(
            create_clause_rejection(IndexType::Search, CreateClause::Storing).as_deref(),
            Some(" STORING clause is not supported when creating search index")
        );
        assert_eq!(
            create_clause_rejection(IndexType::Search, CreateClause::Unique).as_deref(),
            Some(" UNIQUE is not supported when creating search index")
        );
        assert_eq!(
            create_clause_rejection(IndexType::Vector, CreateClause::Unique).as_deref(),
            Some(" UNIQUE is not supported when creating vector index")
        );
        assert_eq!(
            create_clause_rejection(IndexType::Vector, CreateClause::OrReplace),
            None
        );
        assert_eq!(
            create_clause_rejection(IndexType::Vector, CreateClause::Storing),
            None
        );
    }

    #[test]
    fn a_vector_index_reads_its_options_before_the_catalog_and_a_search_index_after() {
        assert!(IndexType::Vector.options_precede_the_catalog());
        assert!(!IndexType::Search.options_precede_the_catalog());
    }

    #[test]
    fn only_a_vector_index_rejects_an_option_name_without_a_position() {
        let rejection = |kind: IndexType| {
            kind.option_target()
                .and_then(|site| site.unknown_name_error("zz_not_an_option"))
        };
        assert_eq!(
            rejection(IndexType::Vector).as_deref(),
            Some("unsupported option zz_not_an_option")
        );
        assert_eq!(rejection(IndexType::Search), None);
    }

    #[test]
    fn a_key_expression_modifier_is_rejected_by_both_kinds_naming_the_kind_written() {
        assert_eq!(
            IndexType::Search.key_expression_modifier(KeyModifier::Direction),
            "Key expression with ASC or DESC option for CREATE SEARCH INDEX is not allowed"
        );
        assert_eq!(
            IndexType::Vector.key_expression_modifier(KeyModifier::Direction),
            "Key expression with ASC or DESC option for CREATE VECTOR INDEX is not allowed"
        );
        assert_eq!(
            IndexType::Search.key_expression_modifier(KeyModifier::NullOrder),
            "Key expression with NULL order option for CREATE SEARCH INDEX is not allowed"
        );
    }

    #[test]
    fn an_alter_action_gate_names_the_index_kind_and_set_as_words_itself_differently() {
        assert_eq!(
            IndexType::Search.alter_action_rejection("RENAME TO"),
            "RENAME TO not supported in ALTER SEARCH INDEX"
        );
        assert_eq!(
            IndexType::Vector.alter_action_rejection("RENAME TO"),
            "RENAME TO not supported in ALTER VECTOR INDEX"
        );
        assert_eq!(
            IndexType::Search.alter_action_rejection("SET DEFAULT COLLATE"),
            "SET DEFAULT COLLATE not supported in ALTER SEARCH INDEX"
        );
        assert_eq!(
            IndexType::Search.alter_action_rejection("SET AS"),
            "ALTER SEARCH INDEX SET AS is not supported"
        );
    }
}
