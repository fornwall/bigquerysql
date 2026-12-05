#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::Statement;
use super::dump::{Dump, Dumper, node};

node!(
    /// `EXPLAIN statement`.
    ExplainStatement { !statement: Box<Statement> }
);
