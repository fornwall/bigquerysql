//! Which parts of GoogleSQL BigQuery enables, for tools that compare this crate with GoogleSQL.
//!
//! GoogleSQL's own corpora exercise language options and statements BigQuery does not enable.
//! These items state the BigQuery side of each difference, so corpus tooling can tell a
//! known BigQuery restriction from a gap in this crate.
//! Parsing and analysis apply the restrictions already; ordinary callers need none of these
//! items.

pub use crate::bigquery::{
    GENERIC_ENTITY_TYPES, GENERIC_SUB_ENTITY_TYPES, UNANALYZED_STATEMENT_KINDS,
    analyzes_statement_kind, reservable_keyword_names, reserves_keyword,
    supports_generic_entity_type,
};
