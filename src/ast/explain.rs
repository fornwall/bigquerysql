use super::Statement;
use super::dump::{Dump, Dumper, node};

node!(
    /// `EXPLAIN statement`.
    ExplainStatement { !statement: Box<Statement> }
);
