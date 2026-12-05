#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::super::dump::{Dump, Dumper, node};
use super::super::{Identifier, PathExpression};
use super::Expr;

node! {
    /// `{field: value, ...}`, the fields of a braced constructor.
    BracedConstructor { ..fields: BracedConstructorField },
    /// One `field: value` of a braced constructor; `comma_separated` is false when the comma
    /// before it was omitted.
    BracedConstructorField {
        !lhs: BracedConstructorLhs, !value: BracedConstructorFieldValue, -comma_separated: bool,
    },
}

node!(
    /// The field name of a braced constructor field and how it updates the field.
    BracedConstructorLhs { !key: Expr, -operation: FieldUpdateOperation }
);

/// How a braced constructor field sets its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum FieldUpdateOperation {
    /// `field: value`, or `field {...}` without a colon.
    #[default]
    UpdateSingle,
    /// `field *: value`
    UpdateMany,
    /// `field ?: value`
    UpdateSingleNoCreation,
}

node! {
    /// The value of a braced constructor field; `colon_prefixed` is false for `field {...}`.
    BracedConstructorFieldValue { !expr: Expr, -colon_prefixed: bool },
    /// One `expression [AS name]` argument of a `NEW type(...)` constructor.
    NewConstructorArg { !expr: Expr, ?name: NewConstructorArgName },
}

node!(
    /// The `AS` name of a [`NewConstructorArg`]: a field name or a parenthesized extension path.
    enum NewConstructorArgName {
        Identifier(Identifier),
        Path(PathExpression),
    }
);
