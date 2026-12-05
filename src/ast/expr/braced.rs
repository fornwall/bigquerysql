use super::super::dump::{Dump, Dumper, node};
use super::super::{Identifier, PathExpression};
use super::Expr;

node! {
    BracedConstructor { ..fields: BracedConstructorField },
    BracedConstructorField {
        !lhs: BracedConstructorLhs, !value: BracedConstructorFieldValue, -comma_separated: bool,
    },
}

node!(BracedConstructorLhs { !key: Expr, -operation: FieldUpdateOperation });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum FieldUpdateOperation {
    #[default]
    UpdateSingle,
    UpdateMany,
    UpdateSingleNoCreation,
}

node! {
    BracedConstructorFieldValue { !expr: Expr, -colon_prefixed: bool },
    NewConstructorArg { !expr: Expr, ?name: NewConstructorArgName },
}

node!(
    enum NewConstructorArgName {
        Identifier(Identifier),
        Path(PathExpression),
    }
);
