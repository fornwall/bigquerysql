use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, PathExpression};

node! {
    DescribeStatement { ?kind: Identifier, !name: PathExpression, ?from: PathExpression },
    ShowStatement { !target: Identifier, ?from: PathExpression, ?like: Expr },
}
