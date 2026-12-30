use std::fmt;

use std::sync::Arc;

use super::{Column, TemplatedFunctionBody};
use crate::resolved::{OutputColumn, TvfArgument};
use crate::types::Type;

/// What a table-valued function argument accepts.
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionArgumentKind {
    /// A scalar expression coercible to this type.
    Scalar(Type),
    /// A scalar expression of any type.
    AnyScalar,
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
    /// The value an omitted optional argument takes.
    pub default_value: Option<crate::resolved::Value>,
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
            default_value: None,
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

    /// Makes the argument optional, with the value an omitted argument takes.
    #[must_use]
    pub fn optional(mut self, default_value: Option<crate::resolved::Value>) -> Self {
        self.optional = true;
        self.default_value = default_value;
        self
    }

    /// Requires a call to pass the argument by name.
    ///
    /// # Panics
    ///
    /// Panics if the argument has no name.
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

/// The declared result of a [`TableValuedFunctionSignature`].
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionResult {
    /// A table whose schema only the call determines.
    AnyRelation,
    /// A table with these columns.
    RelationWithSchema(Vec<Column>),
}

/// The arguments and the declared result of a table-valued function.
#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionSignature {
    /// The parameters, in positional order.
    pub arguments: Vec<TableValuedFunctionArgument>,
    /// The declared result.
    pub result: TableValuedFunctionResult,
}

/// A table-valued function of a [`Catalog`](super::Catalog), which a `FROM` clause can call, such
/// as one created with `CREATE TABLE FUNCTION`. Analysis reads its
/// [`definition`](Self::definition), whose fields a `dyn TableValuedFunction` dereferences to;
/// anything else that the implementing type holds is the catalog's own.
pub trait TableValuedFunction: std::any::Any + Send + Sync {
    /// What analysis reads of the function.
    fn definition(&self) -> &SimpleTableValuedFunction;

    /// The parsed body of a SQL function with an `ANY TYPE` or `ANY TABLE` argument, which
    /// analysis analyzes again for each call; `None`, the default, for any other function.
    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_, crate::ast::Query>> {
        None
    }

    /// The function that a call to one with a [`templated_body`](Self::templated_body) resolves
    /// to, once analysis has analyzed the body for the arguments of the call. The returned
    /// function has `specialized` for its [`definition`](Self::definition), and `output` holds
    /// the columns of its body that supply those of the call. The default fails as unsupported.
    fn specialize_sql_body(
        &self,
        _specialized: SimpleTableValuedFunction,
        _output: Vec<OutputColumn>,
    ) -> crate::Result<Arc<dyn TableValuedFunction>> {
        Err(crate::Error::unsupported(
            "a call to a SQL table function with a templated argument whose catalog does not \
             implement specialize_sql_body",
        ))
    }
}

impl std::ops::Deref for dyn TableValuedFunction {
    type Target = SimpleTableValuedFunction;

    fn deref(&self) -> &SimpleTableValuedFunction {
        self.definition()
    }
}

impl fmt::Debug for dyn TableValuedFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.name_path.fmt(f)
    }
}

/// The name, the signature and the output of a table-valued function.
#[derive(Debug, Clone)]
pub struct SimpleTableValuedFunction {
    /// The function's full identifier path.
    pub name_path: Vec<String>,
    /// The signature that calls are matched against.
    pub signature: TableValuedFunctionSignature,
    /// The columns of a call. If the signature returns
    /// [`AnyRelation`](TableValuedFunctionResult::AnyRelation), they follow those of the call's
    /// first argument, a table.
    pub output_columns: Vec<Column>,
    /// The resolved query of a SQL table function, which materialized view checks and
    /// stored-body nesting limits look through; `None` when there is none to inspect.
    pub resolved_body: Option<crate::resolved::Scan>,
    /// Why calls cannot be analyzed, which analysis reports as unsupported; `None` when they
    /// can.
    pub unsupported_call_reason: Option<String>,
}

impl SimpleTableValuedFunction {
    /// A function whose calls return the columns that its signature declares, if any.
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        signature: TableValuedFunctionSignature,
    ) -> Self {
        Self {
            name_path: name_path.into_iter().map(Into::into).collect(),
            output_columns: match &signature.result {
                TableValuedFunctionResult::RelationWithSchema(columns) => columns.clone(),
                TableValuedFunctionResult::AnyRelation => Vec::new(),
            },
            signature,
            resolved_body: None,
            unsupported_call_reason: None,
        }
    }

    /// The columns of a call with `arguments`; `None` when an output column repeats the name of
    /// one of the table that the call passes.
    pub(crate) fn resolve(&self, arguments: &[TvfArgument]) -> Option<Vec<Column>> {
        let input = match (&self.signature.result, arguments.first()) {
            (TableValuedFunctionResult::AnyRelation, Some(TvfArgument::Relation(input))) => {
                &input.schema[..]
            }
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

impl TableValuedFunction for SimpleTableValuedFunction {
    fn definition(&self) -> &SimpleTableValuedFunction {
        self
    }
}
