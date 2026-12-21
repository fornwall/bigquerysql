use super::node::node;
use super::{Expr, Identifier, Statement};

node! {
    /// A statement prefixed with a statement-level hint, as in `@{key = value} SELECT ...`.
    HintedStatement { hint: Hint, statement: Box<Statement> },
    /// A hint, `@shard_count`, `@{entry, ...}` or both, as in `@5 @{key = value}`.
    Hint { shard_count: Option<Box<Expr>>, entries: Vec<HintEntry> },
    /// One `[qualifier.]name = value` entry of a hint.
    HintEntry { qualifier: Option<Identifier>, name: Identifier, value: Box<Expr> },
}
