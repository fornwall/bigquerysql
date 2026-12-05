#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier};

node! {
    /// `OPTIONS (name = value, ...)`.
    OptionsList { ..entries: OptionsEntry },
    /// One `name = value`, `name += value` or `name -= value` entry of an `OPTIONS` list.
    OptionsEntry { !name: Identifier, -op: AssignmentOp, !value: Expr },
}

/// The operator of an [`OptionsEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssignmentOp {
    /// `=`
    Assign,
    /// `+=`
    AddAssign,
    /// `-=`
    SubAssign,
}
