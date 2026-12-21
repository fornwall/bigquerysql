use super::node::node;
use super::{Alias, Expr, Identifier, OptionsList, PathExpression};

node! {
    /// `IMPORT MODULE name [AS alias]` or `IMPORT PROTO 'file' [INTO alias]`.
    ImportStatement {
        -kind: ImportKind, name: Expr, alias: Option<AsOrIntoAlias>, options: Option<OptionsList>,
    },
}

/// What an [`ImportStatement`] imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// `IMPORT MODULE`
    Module,
    /// `IMPORT PROTO`
    Proto,
}

node! {
    /// The `AS alias` or `INTO alias` of an [`ImportStatement`].
    enum AsOrIntoAlias {
        As(Alias),
        Into(IntoAlias),
    },
    /// `INTO alias`.
    IntoAlias { name: Identifier },
    /// `MODULE name [OPTIONS (...)]`.
    ModuleStatement { name: PathExpression, options: Option<OptionsList> },
}
