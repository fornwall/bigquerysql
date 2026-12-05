#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, affixed_labels, node};
use super::{Expr, Identifier, PathExpression};
use crate::error::Span;

node!(
    /// A written type, such as `INT64`, `STRING(10) COLLATE 'und:ci'` or
    /// `ARRAY<STRUCT<a INT64>>`.
    Type label: |n| n.kind.label(), {
        !kind: {TypeKind}, ?parameters: TypeParameterList, ?collate: Collate,
    }
);

/// The shape of a written [`Type`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeKind {
    /// A named type such as `INT64` or `my.proto.Message`.
    Simple(PathExpression),
    /// `ARRAY<element>`.
    Array(Box<Type>),
    /// `STRUCT<[name] type, ...>`.
    Struct(Vec<StructField>),
    /// `RANGE<element>`.
    Range(Box<Type>),
    /// `MAP<key, value>`.
    Map { key: Box<Type>, value: Box<Type> },
    /// `FUNCTION<(argument, ...) -> result>`.
    Function {
        args: FunctionTypeArgList,
        result: Box<Type>,
    },
}

affixed_labels!(TypeKind, fn label, "", "Type", [Simple, Array, Struct, Range, Map, Function]);

impl Dump for TypeKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            TypeKind::Simple(path) => path.dump(d),
            TypeKind::Array(element) | TypeKind::Range(element) => element.dump(d),
            TypeKind::Struct(fields) => d.each(fields),
            TypeKind::Map { key, value } => {
                key.dump(d);
                value.dump(d);
            }
            TypeKind::Function { args, result } => {
                args.dump(d);
                result.dump(d);
            }
        }
    }
}

node! {
    /// One `[name] type` field of a `STRUCT<...>` type.
    StructField { ?name: Identifier, !ty: Type },
    /// The argument types of a `FUNCTION<...>` type.
    FunctionTypeArgList { ..types: Type },
    /// The parenthesized parameters of a type, as in `NUMERIC(10, 2)` or `STRING(MAX)`.
    TypeParameterList { ..parameters: TypeParameter },
}

/// One type parameter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeParameter {
    /// A literal, such as `10`.
    Literal(Expr),
    /// `MAX`.
    Max(Span),
}

impl Dump for TypeParameter {
    fn dump(&self, d: &mut Dumper) {
        match self {
            TypeParameter::Literal(expr) => expr.dump(d),
            TypeParameter::Max(span) => d.line("MaxLiteral()", *span),
        }
    }
}

node!(
    /// `COLLATE collation_name`.
    Collate { !value: Expr }
);
