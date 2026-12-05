use super::dump::{Dump, Dumper, node};
use super::{Alias, Expr, Identifier, OptionsList, PathExpression};

node!(ImportStatement {
    -kind: ImportKind, !name: Expr, ?alias: AsOrIntoAlias, ?options: OptionsList,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    Module,
    Proto,
}

node!(
    enum AsOrIntoAlias {
        As(Alias),
        Into(IntoAlias),
    }
);

node! {
    IntoAlias { !name: Identifier },
    ModuleStatement { !name: PathExpression, ?options: OptionsList },
}
