#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Alias, Expr, Identifier, OptionsList, PathExpression};

node!(
    /// `IMPORT MODULE name [AS alias]` or `IMPORT PROTO 'file' [INTO alias]`.
    ImportStatement {
        -kind: ImportKind, !name: Expr, ?alias: AsOrIntoAlias, ?options: OptionsList,
    }
);

/// What an [`ImportStatement`] imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// `IMPORT MODULE`
    Module,
    /// `IMPORT PROTO`
    Proto,
}

node!(
    /// The `AS alias` or `INTO alias` of an [`ImportStatement`].
    enum AsOrIntoAlias {
        As(Alias),
        Into(IntoAlias),
    }
);

node! {
    /// `INTO alias`.
    IntoAlias { !name: Identifier },
    /// `MODULE name [OPTIONS (...)]`.
    ModuleStatement { !name: PathExpression, ?options: OptionsList },
}
