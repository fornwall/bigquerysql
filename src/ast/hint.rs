#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, Statement};

node! {
    /// A statement prefixed with a statement-level hint, as in `@{key = value} SELECT ...`.
    HintedStatement { !hint: Hint, !statement: Box<Statement> },
    /// A hint, `@shard_count`, `@{entry, ...}` or both, as in `@5 @{key = value}`.
    Hint { ?shard_count: Box<Expr>, ..entries: HintEntry },
    /// One `[qualifier.]name = value` entry of a hint.
    HintEntry { ?qualifier: Identifier, !name: Identifier, !value: Box<Expr> },
}
