//! How BigQuery narrows GoogleSQL, for tools that compare this crate with upstream GoogleSQL.
//!
//! GoogleSQL's own corpora exercise language options and statements BigQuery does not enable.
//! These items state the BigQuery side of each difference, so corpus tooling can tell a
//! measured BigQuery restriction from a gap in this crate. Parsing and analysis apply them
//! already; ordinary callers need none of them.

pub use crate::analyzer::is_a_report_format_refusal;
pub use crate::analyzer::is_an_unregistered_differential_privacy_function;
pub use crate::product::{
    GENERIC_ENTITY_TYPES, GENERIC_SUB_ENTITY_TYPES, STATEMENT_KINDS_THE_ANALYZER_LACKS,
    analyzes_statement_kind, reservable_keyword_names, reserves_keyword,
    supports_generic_entity_type,
};
