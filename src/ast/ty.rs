use super::node::{Kind as _, node};
use super::{Expr, Identifier, PathExpression};

node! {
    /// A written type, such as `INT64`, `STRING(10) COLLATE 'und:ci'` or
    /// `ARRAY<STRUCT<a INT64>>`.
    Type {
        kind: TypeKind, parameters: Option<TypeParameterList>, collate: Option<Collate>,
    } as format!("{}Type", kind.name()),
    /// The constructor of a [`Type`].
    kind TypeKind {
        /// A named type such as `INT64`; a path of several names parses too.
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
    },
    /// One `[name] type` field of a `STRUCT<...>` type.
    StructField { name: Option<Identifier>, ty: Type },
    /// The argument types of a `FUNCTION<...>` type.
    list FunctionTypeArgList { Type },
    /// The parenthesized parameters of a type, as in `NUMERIC(10, 2)` or `STRING(MAX)`.
    list TypeParameterList { TypeParameter },
    /// One type parameter.
    enum TypeParameter {
        /// A literal, such as `10`.
        Literal(Expr),
        /// `MAX`.
        Max {} as "MaxLiteral()",
    },
    /// `COLLATE collation_name`.
    Collate { value: Expr },
}
