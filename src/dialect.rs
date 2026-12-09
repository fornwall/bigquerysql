//! How BigQuery narrows GoogleSQL, for tools that compare this crate with upstream GoogleSQL.
//!
//! GoogleSQL's own corpora exercise language options and statements BigQuery does not enable.
//! These items state the BigQuery side of each difference, so corpus tooling can tell a
//! measured BigQuery restriction from a gap in this crate, and [`ErrorExt`] and
//! [`DeprecationWarningExt`] render errors and warnings as GoogleSQL's tools print them.
//! Parsing and analysis apply the restrictions already; ordinary callers need none of these
//! items.

use std::fmt::Write as _;

pub use crate::analyzer::is_report_format_refusal;
pub use crate::analyzer::is_unregistered_differential_privacy_function;
pub use crate::product::{
    GENERIC_ENTITY_TYPES, GENERIC_SUB_ENTITY_TYPES, UNANALYZED_STATEMENT_KINDS,
    analyzes_statement_kind, reservable_keyword_names, reserves_keyword,
    supports_generic_entity_type,
};

/// Renders an [`Error`](crate::Error) as GoogleSQL's own tools print it, to compare it with
/// GoogleSQL's test corpora. Bring it into scope with `use bigquerysql::dialect::ErrorExt as _;`.
pub trait ErrorExt {
    /// The error as GoogleSQL's tools print it: `ERROR: message`, followed by
    /// ` [at line:column]` when positioned, where BigQuery's rendering, the error's `Display`,
    /// appends ` at [line:column]`.
    #[must_use]
    fn upstream_string(&self) -> String;
}

impl ErrorExt for crate::Error {
    fn upstream_string(&self) -> String {
        let mut rendered = String::from("ERROR: ");
        // Writing to a String cannot fail.
        let _ = self.write_sentence(&mut rendered);
        if let Some(position) = self.position {
            let _ = write!(rendered, " [at {position}]");
        }
        rendered
    }
}

/// Renders a [`DeprecationWarning`](crate::DeprecationWarning) as GoogleSQL's own tools print
/// it, to compare it with GoogleSQL's test corpora. Bring it into scope with
/// `use bigquerysql::dialect::DeprecationWarningExt as _;`.
pub trait DeprecationWarningExt {
    /// The warning as GoogleSQL's tools print it: its message followed by ` [at line:column]`,
    /// then the line of `sql` the warning is on and a caret under its column. The warning's
    /// own [`caret_string`](crate::DeprecationWarning::caret_string) follows the message with
    /// BigQuery's ` at [line:column]` instead.
    #[must_use]
    fn upstream_caret_string(&self, sql: &str) -> String;
}

impl DeprecationWarningExt for crate::DeprecationWarning {
    fn upstream_caret_string(&self, sql: &str) -> String {
        let position = self.position();
        crate::error::with_caret_line(
            format!("{} [at {position}]", self.message()),
            position.column,
            self.span(),
            sql,
        )
    }
}
