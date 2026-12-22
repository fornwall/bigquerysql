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
        Err(Error::bigquery_restriction(span, message))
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

    /// What an item of the index may set.
    pub(crate) const fn item_option_target(self) -> OptionTarget {
        match self {
            IndexType::Search => OptionTarget::SearchIndexColumn,
            IndexType::Vector => OptionTarget::VectorIndexColumn,
        }
    }

    /// The error of the clauses that BigQuery refuses before it looks up the table.
    pub(crate) fn unsupported_create_clause(
        self,
        stmt: &ast::CreateIndexStatement,
    ) -> Option<Error> {
        let of_search = |present: bool| (present && self == IndexType::Search).then_some(stmt.span);
        let clauses = [
            ("UNIQUE", stmt.is_unique.then_some(stmt.span)),
            (
                "UNNEST clause",
                stmt.unnest.as_ref().map(|clause| clause.span),
            ),
            ("OR REPLACE clause", of_search(stmt.is_or_replace)),
            ("STORING clause", of_search(stmt.storing.is_some())),
        ];
        let (clause, span) = clauses.into_iter().find(|(_, span)| span.is_some())?;
        let index = self.sql().to_lower();
        let message = format!(" {clause} is not supported when creating {index}");
        Some(Error::bigquery_restriction(span, message))
    }

    pub(crate) fn unsupported_alter_action(self, action: &str) -> String {
        match action {
            "SET AS" => format!("ALTER {} SET AS is not supported", self.sql()),
            _ => format!("{action} not supported in ALTER {}", self.sql()),
        }
    }

    pub(crate) fn missing_on_clause(self, verb: DdlVerb) -> Error {
        Error::bigquery_restriction(
            None,
            format!(
                "{} {} statement must have the ON <table> clause.",
                verb.sql(),
                self.sql()
            ),
        )
    }
}
