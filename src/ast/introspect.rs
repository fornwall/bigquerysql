use super::node::node;
use super::{Expr, Identifier, PathExpression};

node! {
    /// `DESCRIBE [object_kind] name [FROM path]`.
    DescribeStatement {
        kind: Option<Identifier>, name: PathExpression, from: Option<PathExpression>,
    },
    /// `SHOW target [FROM path] [LIKE pattern]`.
    ShowStatement { target: Identifier, from: Option<PathExpression>, like: Option<Expr> },
}
