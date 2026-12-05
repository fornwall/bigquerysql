#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, IdentifierList};

node! {
    /// `SET variable = value` for a script variable.
    SingleAssignment { !variable: Identifier, !value: Expr },
    /// `SET @parameter = value`.
    ParameterAssignment { !parameter: Expr, !value: Expr },
    /// `SET @@system_variable = value`.
    SystemVariableAssignment { !variable: Expr, !value: Expr },
    /// `SET (variable, ...) = value`, assigning the fields of a struct value in order.
    AssignmentFromStruct { !variables: IdentifierList, !value: Expr },
}
