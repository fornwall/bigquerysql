use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier};

node! {
    OptionsList { ..entries: OptionsEntry },
    OptionsEntry { !name: Identifier, -op: AssignmentOp, !value: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssignmentOp {
    Assign,
    AddAssign,
    SubAssign,
}
