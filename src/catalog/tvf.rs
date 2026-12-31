use std::sync::Arc;

use super::{Column, TemplatedFunctionBody};
use crate::resolved::{QueryStmt, TvfArgument};
use crate::types::Type;

/// What a table-valued function argument accepts.
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionArgumentKind {
    /// A scalar expression coercible to this type.
    Scalar(Type),
    /// A scalar expression of any type.
    AnyScalar,
    /// A scalar expression of any `STRUCT` type.
    AnyStruct,
    /// A `MODEL` argument.
    Model,
    /// A `TABLE` argument or subquery with any schema.
    AnyRelation,
    /// A `TABLE` argument or subquery providing these columns, matched by name, among others.
    RelationWithSchema(Vec<Column>),
}

impl TableValuedFunctionArgumentKind {
    /// Whether the argument takes a table.
    pub fn is_relation(&self) -> bool {
        matches!(self, Self::AnyRelation | Self::RelationWithSchema(_))
    }

    /// The required type of a [`Scalar`](Self::Scalar) argument.
    pub(crate) fn scalar_type(&self) -> Option<&Type> {
        match self {
            Self::Scalar(ty) => Some(ty),
            _ => None,
        }
    }
}

/// One parameter of a [`TableValuedFunctionSignature`].
#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionArgument {
    /// The parameter name, which a call may use as `name => value`.
    pub name: Option<String>,
    /// What the argument accepts.
    pub kind: TableValuedFunctionArgumentKind,
    /// Whether a call may omit the argument.
    pub optional: bool,
    /// Whether a call must pass the argument by name.
    pub named_only: bool,
    /// Whether a call must pass the argument by position.
    pub positional_only: bool,
}

impl TableValuedFunctionArgument {
    /// A required unnamed argument that a call may pass by position.
    pub fn new(kind: TableValuedFunctionArgumentKind) -> Self {
        Self {
            name: None,
            kind,
            optional: false,
            named_only: false,
            positional_only: false,
        }
    }

    /// A required named scalar argument of the given type.
    pub fn scalar(name: impl Into<String>, ty: Type) -> Self {
        Self::positional(ty).with_name(name)
    }

    /// A required unnamed scalar argument of the given type.
    pub fn positional(ty: Type) -> Self {
        Self::new(TableValuedFunctionArgumentKind::Scalar(ty))
    }

    /// Names the argument.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Lets a call omit the argument.
    #[must_use]
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    /// Requires a call to pass the argument by its name, which it must have.
    #[must_use]
    pub fn named_only(mut self) -> Self {
        assert!(self.name.is_some(), "a named-only TVF argument has a name");
        self.named_only = true;
        self
    }

    /// Requires a call to pass the argument by position.
    #[must_use]
    pub fn positional_only(mut self) -> Self {
        self.positional_only = true;
        self
    }
}

/// The arguments and the declared result of a table-valued function.
#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionSignature {
    /// The parameters, in positional order.
    pub arguments: Vec<TableValuedFunctionArgument>,
    /// The columns of the table that a call returns; `None` if only the call determines them.
    pub result: Option<Vec<Column>>,
}

/// A table-valued function of a [`Catalog`](super::Catalog), which dereferences to its definition.
pub trait TableValuedFunction: std::any::Any + Send + Sync {
    /// What analysis reads of the function.
    fn definition(&self) -> &SimpleTableValuedFunction;

    /// The parsed body of a SQL function with an `ANY TYPE` or `ANY TABLE` argument, analyzed again
    /// for each call.
    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_, crate::ast::Query>> {
        None
    }

    /// The function that a call to one with a [`templated_body`](Self::templated_body) resolves to:
    /// this one, with the definition `specialized`. The default is unsupported.
    fn specialize_sql_body(
        &self,
        _specialized: SimpleTableValuedFunction,
    ) -> crate::Result<Arc<dyn TableValuedFunction>> {
        Err(crate::Error::unsupported(
            "a call to a SQL table function with a templated argument whose catalog does not \
             implement specialize_sql_body",
        ))
    }
}

/// The name, the signature and the output of a table-valued function.
#[derive(Debug, Clone)]
pub struct SimpleTableValuedFunction {
    /// The function's full identifier path.
    pub name_path: Vec<String>,
    /// The project of a stored function, which errors about a call in a stored body name.
    pub project: Option<String>,
    /// The signature that calls are matched against.
    pub signature: TableValuedFunctionSignature,
    /// The columns of a call. Without a `result` in the signature, they follow those of the first
    /// argument.
    pub output_columns: Vec<Column>,
    /// The query of a SQL table function, for the checks of materialized views and nesting limits.
    pub resolved_body: Option<QueryStmt>,
}

impl SimpleTableValuedFunction {
    /// A function whose calls return the columns that its signature declares, if any.
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        signature: TableValuedFunctionSignature,
    ) -> Self {
        Self {
            name_path: name_path.into_iter().map(Into::into).collect(),
            project: None,
            output_columns: signature.result.clone().unwrap_or_default(),
            signature,
            resolved_body: None,
        }
    }

    /// The columns of a call; `None` when one repeats the name of a column of the table passed.
    pub(crate) fn resolve(&self, arguments: &[TvfArgument]) -> Option<Vec<Column>> {
        let input = match (&self.signature.result, arguments.first()) {
            (None, Some(TvfArgument::Relation(input))) => &input.schema[..],
            _ => &[],
        };
        let mut repeats = self
            .output_columns
            .iter()
            .map(|output| input.iter().any(|column| column.name == output.name));
        let is_ambiguous = repeats.any(|repeats| repeats);
        (!is_ambiguous).then(|| [input, &self.output_columns].concat())
    }
}
