#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{CreateScope, Expr, PathExpression};

node!(
    /// `CREATE CONSTANT name = value`.
    create CreateConstantStatement {
        !name: PathExpression, !value: Expr, -scope: CreateScope, -is_or_replace: bool,
        -is_if_not_exists: bool,
    }
);
