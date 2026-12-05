use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, Statement};

node! {
    HintedStatement { !hint: Hint, !statement: Box<Statement> },
    Hint { ?shard_count: Box<Expr>, ..entries: HintEntry },
    HintEntry { ?qualifier: Identifier, !name: Identifier, !value: Box<Expr> },
}
