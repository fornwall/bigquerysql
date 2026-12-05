use super::dump::{Dump, Dumper, affixed_labels, node};
use super::{Expr, Identifier, PathExpression};
use crate::error::Span;

node!(Type label: |n| n.kind.label(), {
    !kind: {TypeKind}, ?parameters: TypeParameterList, ?collate: Collate,
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeKind {
    Simple(PathExpression),
    Array(Box<Type>),
    Struct(Vec<StructField>),
    Range(Box<Type>),
    Map {
        key: Box<Type>,
        value: Box<Type>,
    },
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
    StructField { ?name: Identifier, !ty: Type },
    FunctionTypeArgList { ..types: Type },
    TypeParameterList { ..parameters: TypeParameter },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeParameter {
    Literal(Expr),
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

node!(Collate { !value: Expr });
