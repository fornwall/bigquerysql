#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, PathExpression};

node! {
    /// `DESCRIBE [object_kind] name [FROM path]`.
    DescribeStatement { ?kind: Identifier, !name: PathExpression, ?from: PathExpression },
    /// `SHOW target [FROM path] [LIKE pattern]`.
    ShowStatement { !target: Identifier, ?from: PathExpression, ?like: Expr },
}
