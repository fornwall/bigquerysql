use super::node::node;
use super::{Expr, Identifier};
use crate::labelled_enum::labelled_enum;

node! {
    /// `OPTIONS (name = value, ...)`.
    list OptionsList { OptionsEntry },
    /// One `name = value`, `name += value` or `name -= value` entry of an `OPTIONS` list.
    OptionsEntry { name: Identifier, -op: AssignmentOp, value: Expr },
}

labelled_enum! {
    /// The operator of an [`OptionsEntry`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AssignmentOp {
        /// `=`
        Assign => "=",
        /// `+=`
        AddAssign => "+=",
        /// `-=`
        SubAssign => "-=",
    }
    pub fn label(self) -> &'static str;
}
