use super::Statement;
use super::node::node;

node!(
    /// `EXPLAIN statement`.
    ExplainStatement { !statement: Box<Statement> }
);
