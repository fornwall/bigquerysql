use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::bigquery::DdlVerb;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result, Span};
use crate::resolved::IndexType;

impl ast::IndexType {
    /// The resolved index type of a statement BigQuery supports, or its error for another.
    pub(crate) fn check_statement(self, verb: DdlVerb, span: Span) -> Result<IndexType> {
        let (span, message) = match (self, verb) {
            (ast::IndexType::Search, _) => return Ok(IndexType::Search),
            (ast::IndexType::Vector, _) => return Ok(IndexType::Vector),
            (ast::IndexType::Default, _) => {
                (Some(span), format!("{} INDEX is not supported", verb.sql()))
            }
            (ast::IndexType::Ai, DdlVerb::Alter) => (
                None,
                "Unsupported index type in ALTER INDEX statement: 3".to_string(),
            ),
            (ast::IndexType::Ai, DdlVerb::Create | DdlVerb::Drop) => {
                (None, format!("{} AI INDEX is not supported", verb.sql()))
            }
        };
        Err(Error::product_restriction(span, message))
    }
}

impl IndexType {
    pub(crate) const fn sql(self) -> &'static str {
        match self {
            IndexType::Search => "SEARCH INDEX",
            IndexType::Vector => "VECTOR INDEX",
        }
    }

    pub(crate) const fn option_target(self) -> OptionTarget {
        match self {
            IndexType::Search => OptionTarget::SearchIndex,
            IndexType::Vector => OptionTarget::VectorIndex,
        }
    }

    pub(crate) fn unsupported_create_clause(
        self,
        stmt: &ast::CreateIndexStatement,
    ) -> Option<String> {
        let is_search = self == IndexType::Search;
        let clause = if is_search && stmt.is_or_replace {
            "OR REPLACE clause"
        } else if stmt.is_unique {
            "UNIQUE"
        } else if is_search && stmt.storing.is_some() {
            "STORING clause"
        } else {
            return None;
        };
        Some(format!(
            " {clause} is not supported when creating {}",
            self.sql().to_lower()
        ))
    }

    pub(crate) fn unsupported_alter_action(self, action: &str) -> String {
        match action {
            "SET AS" => format!("ALTER {} SET AS is not supported", self.sql()),
            _ => format!("{action} not supported in ALTER {}", self.sql()),
        }
    }

    pub(crate) fn missing_on_clause(self, verb: DdlVerb) -> Error {
        Error::product_restriction(
            None,
            format!(
                "{} {} statement must have the ON <table> clause.",
                verb.sql(),
                self.sql()
            ),
        )
    }
}

pub(crate) const NON_PATH_KEY_EXPRESSION: &str =
    "Non-path index key expression for CREATE INDEX is not supported yet";
pub(crate) const VECTOR_OPTIONS_CANNOT_BE_EMPTY: &str = "Vector Index options cannot be empty.";
pub(crate) const VECTOR_INDEX_TYPE_IS_REQUIRED: &str = "Index type is required.";
pub(crate) const VECTOR_INDEX_TYPE: &str = "index_type";
