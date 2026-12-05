use super::dump::{Dump, Dumper, node};
use super::{Expr, Identifier, IdentifierList};

node! {
    SingleAssignment { !variable: Identifier, !value: Expr },
    ParameterAssignment { !parameter: Expr, !value: Expr },
    SystemVariableAssignment { !variable: Expr, !value: Expr },
    AssignmentFromStruct { !variables: IdentifierList, !value: Expr },
}
