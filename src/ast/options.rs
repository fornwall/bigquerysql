use super::*;

node! {
    /// `OPTIONS (name = value, ...)`.
    list OptionsList { OptionsEntry },
    /// One `name = value`, `name += value` or `name -= value` entry of an `OPTIONS` list.
    OptionsEntry { name: Identifier, -op: AssignmentOp, value: Expr },
}

labelled_enum! {
    /// The operator of an [`OptionsEntry`].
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
