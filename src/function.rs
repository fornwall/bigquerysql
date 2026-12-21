use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::Type;

pub use crate::analyzer::functions::builtins::BuiltinFunction;

pub(crate) fn bare_function_name(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(_, bare)| bare)
}

/// Whether a function is scalar, aggregate, or analytic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FunctionKind {
    /// Computes one value per row.
    Scalar,
    /// Computes one value per group, or per window when called with `OVER`.
    Aggregate,
    /// Callable only with `OVER`, such as `RANK`.
    Analytic,
}

/// Whether a signature argument is required, optional, or repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgumentCardinality {
    /// Exactly one argument.
    Required,
    /// Zero or one argument.
    Optional,
    /// Zero or more arguments.
    Repeated,
}

/// Whether a window function's `OVER` clause takes an `ORDER BY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOrdering {
    /// `ORDER BY` is rejected.
    Unsupported,
    /// `ORDER BY` is allowed.
    Optional,
    /// `ORDER BY` is required.
    Required,
}

/// The `OVER` clause a function accepts when called as a window function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSupport {
    /// Whether the window takes an `ORDER BY`.
    pub ordering: WindowOrdering,
    /// Whether the window takes a frame (`ROWS` or `RANGE`); without one written, such a
    /// function gets the default frame.
    pub framing: bool,
    /// Whether the call takes `IGNORE NULLS` or `RESPECT NULLS`.
    pub null_handling: bool,
}

/// The declared type of a user-defined function argument.
#[derive(Debug, Clone, PartialEq)]
pub enum UserDefinedArgumentType {
    /// A SQL type.
    Concrete(Type),
    /// Any type, the same for every argument declared this way: a call's arguments of this kind
    /// must have a common supertype, which they are coerced to. Only a function that is not a
    /// routine declares this; a SQL function with an `ANY TYPE` argument has a
    /// [`TemplatedFunctionBody`] instead.
    Any1,
}

impl UserDefinedArgumentType {
    pub(crate) fn short_type_name(&self) -> String {
        match self {
            UserDefinedArgumentType::Concrete(ty) => ty.short_type_name(),
            UserDefinedArgumentType::Any1 => "T1".to_owned(),
        }
    }
}

/// One argument of a [`UserDefinedFunctionSignature`].
#[derive(Debug, Clone, PartialEq)]
pub struct UserDefinedArgument {
    /// The argument's declared name; `None` if it has none.
    pub name: Option<String>,
    /// The argument's declared type.
    pub ty: UserDefinedArgumentType,
    /// Whether the argument is required, optional or repeated.
    pub cardinality: ArgumentCardinality,
    /// Whether an aggregate function declares the argument `NOT AGGREGATE`, so a call
    /// passes it a constant rather than a per-row value.
    pub is_not_aggregate: bool,
}

impl UserDefinedArgument {
    /// A required argument named `name` of type `ty`, as `CREATE FUNCTION` declares one.
    pub fn new(name: impl Into<String>, ty: Type) -> Self {
        UserDefinedArgument {
            name: Some(name.into()),
            ty: UserDefinedArgumentType::Concrete(ty),
            cardinality: ArgumentCardinality::Required,
            is_not_aggregate: false,
        }
    }
}

/// One overload of a user-defined function: its arguments and result type.
#[derive(Debug, Clone, PartialEq)]
pub struct UserDefinedFunctionSignature {
    /// The arguments in declaration order.
    pub arguments: Vec<UserDefinedArgument>,
    /// The type a call returns.
    pub result_type: Type,
}

/// The clauses that calls to a function which is not a routine may use, though BigQuery
/// rejects them in calls to every routine; see
/// [`UserDefinedFunction::catalog_function_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogFunctionOptions {
    /// The `OVER` clause a call may have; `None` rejects `OVER`.
    pub window: Option<WindowSupport>,
    /// Whether an aggregate call takes `ORDER BY` and `LIMIT` inside its argument list.
    pub order_by_and_limit: bool,
}

/// The analyzed body of a SQL function.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedFunctionBody<'a> {
    /// The body's expression.
    pub expr: &'a crate::resolved::Expr,
    /// The aggregates an aggregate function's body computes, which `expr` refers to by
    /// column; empty for a scalar function.
    pub aggregate_expression_list: &'a [crate::resolved::ComputedColumn],
}

/// The parsed body of a SQL function with an `ANY TYPE` argument, which each call analyzes
/// for the types of the arguments it passes.
#[derive(Debug, Clone, Copy)]
pub struct TemplatedFunctionBody<'a> {
    /// The declared signature, with its `ANY TYPE` arguments.
    pub signature: &'a crate::resolved::ScalarFunctionSignature,
    /// The SQL text `expression`'s spans refer to.
    pub source: &'a str,
    /// The body's expression.
    pub expression: &'a crate::ast::Expr,
    /// The project that owns a persistent function, which qualifies the `dataset.table` paths
    /// in its body through
    /// [`Catalog::table_path_in_project`](crate::Catalog::table_path_in_project); `None` for a
    /// temporary function.
    pub default_project: Option<&'a str>,
}

impl<'a> ResolvedFunctionBody<'a> {
    /// The body's expression and any aggregate expressions it computes.
    pub fn nodes(self) -> impl DoubleEndedIterator<Item = crate::resolved::visit::Node<'a>> {
        std::iter::once(crate::resolved::visit::Node::Expr(self.expr)).chain(
            self.aggregate_expression_list
                .iter()
                .map(crate::resolved::visit::Node::ComputedColumn),
        )
    }
}

/// A function the catalog provides, such as a SQL or JavaScript UDF: its name, kind and
/// signatures, which calls are matched against, and for a SQL function, optionally its body.
///
/// Only the last four methods are required. Analysis checks a call to the function as
/// BigQuery checks a call to a routine, a function created with `CREATE FUNCTION`, unless
/// [`catalog_function_options`](Self::catalog_function_options) says otherwise.
pub trait UserDefinedFunction: fmt::Debug + Send + Sync {
    /// How error messages write the function's name; `None`, the default, writes its
    /// [`name_path`](Self::name_path) joined with dots.
    fn name_in_errors(&self) -> Option<FunctionNameInErrors<'_>> {
        None
    }

    /// The clauses calls to the function may use that BigQuery rejects in calls to a routine.
    /// `None`, the default, makes the function a routine, so calls to it reject `OVER`, and an
    /// aggregate's `ORDER BY` and `LIMIT` inside its argument list.
    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        None
    }

    /// The parsed body of a SQL function with an `ANY TYPE` argument, which analysis analyzes
    /// again for each call; `None`, the default, for any other function.
    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        None
    }

    /// The function a call to a function with a [`templated_body`](Self::templated_body)
    /// resolves to, once analysis has analyzed the body for the call's argument types:
    /// `signature` holds those types and the result type, and `body` the analyzed body. The
    /// returned function keeps this function's name and returns `body` from
    /// [`resolved_body`](Self::resolved_body). The default fails as unsupported.
    fn specialize_sql_body(
        &self,
        _signature: UserDefinedFunctionSignature,
        _body: crate::resolved::Expr,
    ) -> crate::Result<Arc<dyn UserDefinedFunction>> {
        Err(crate::Error::unsupported(
            "a call to a SQL function with an ANY TYPE argument whose catalog does not implement \
             specialize_sql_body",
        ))
    }

    /// The analyzed body of a SQL function, so that the rules checked on a query, such as a
    /// materialized view's, also reach the functions it calls; `None`, the default, when the
    /// catalog does not have it.
    fn resolved_body(&self) -> Option<ResolvedFunctionBody<'_>> {
        None
    }

    /// Whether the function is written in SQL, even when the catalog has no body for it. The
    /// default is whether it has a [`resolved_body`](Self::resolved_body) or a
    /// [`templated_body`](Self::templated_body).
    fn is_sql_function(&self) -> bool {
        self.resolved_body().is_some() || self.templated_body().is_some()
    }

    /// The name a SQL function's body gives the argument at `index`, which errors about a
    /// collated argument quote; it can differ from the name in its signature. The default
    /// is `None`.
    fn sql_parameter_name(&self, _index: usize) -> Option<&str> {
        None
    }

    /// Whether calls can return different results for the same arguments, like `RAND()`:
    /// such calls never match one another, as in `GROUP BY`, and are never constant. BigQuery
    /// treats no SQL or JavaScript function as volatile, whatever its body; the default is
    /// `false`.
    fn is_volatile(&self) -> bool {
        false
    }

    /// Returns `self`, so a caller can downcast to its own function type.
    fn as_any(&self) -> &dyn std::any::Any;
    /// The function's name, one element per dotted part.
    fn name_path(&self) -> &[String];
    /// Whether the function is scalar, aggregate or analytic.
    fn kind(&self) -> FunctionKind;
    /// The overloads a call resolves against.
    fn signatures(&self) -> &[UserDefinedFunctionSignature];
}

impl dyn UserDefinedFunction + '_ {
    pub(crate) fn sql_name(&self) -> String {
        let path = self.name_path().join(".");
        match self.name_in_errors() {
            Some(name) => name.sql_name(&path),
            None => path,
        }
    }
}

/// How error messages write a function's name, where that differs from its dotted name path.
///
/// BigQuery's errors about a misplaced or repeated named argument in a call to a routine write
/// the routine's function group before its name, as in
/// `Lazy_resolution_function:dataset.f` for a SQL function; without a group, analysis reports
/// such a call as unsupported. The other fields reproduce how GoogleSQL's test catalog writes
/// function names.
#[derive(Debug, Clone, Copy)]
pub struct FunctionNameInErrors<'a> {
    /// The function group, written as `group:name` in errors about named arguments.
    pub group: &'a str,
    /// Whether the other errors, and the signatures they list, write the name in upper case.
    pub upper_case: bool,
    /// Whether the other errors write `group:name` too, though the signatures they list do not.
    pub group_in_every_error: bool,
}

impl FunctionNameInErrors<'_> {
    pub(crate) fn full_name(self, path: &str) -> String {
        format!("{}:{path}", self.group)
    }

    pub(crate) fn sql_name(self, path: &str) -> String {
        let mut name = if self.group_in_every_error {
            self.full_name(path)
        } else {
            path.to_owned()
        };
        if self.upper_case {
            name.make_ascii_uppercase();
        }
        name
    }

    pub(crate) fn signature_name(self, path: &str) -> String {
        let mut name = path.to_owned();
        if self.upper_case {
            name.make_ascii_uppercase();
        }
        name
    }
}

/// The resolved identity of a builtin or catalog-provided function.
#[derive(Debug, Clone)]
pub enum Function {
    /// A BigQuery builtin function or operator.
    Builtin(BuiltinFunction),
    /// A function the catalog provides.
    UserDefined(Arc<dyn UserDefinedFunction>),
}

impl Function {
    /// The builtin's registered name or the catalog function's dotted path.
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Function::Builtin(function) => Cow::Borrowed(function.registered_name()),
            Function::UserDefined(function) => Cow::Owned(function.name_path().join(".")),
        }
    }

    /// The name a call used: the alias at the index `alias` of [`BuiltinFunction::aliases`], or
    /// the function's own name.
    pub(crate) fn called_name(&self, alias: Option<u8>) -> Cow<'_, str> {
        match (self, alias) {
            (Function::Builtin(function), Some(at)) => {
                Cow::Borrowed(function.aliases()[usize::from(at)])
            }
            _ => self.name(),
        }
    }

    /// Whether the function is scalar, aggregate or analytic.
    pub fn kind(&self) -> FunctionKind {
        match self {
            Function::Builtin(function) => function.kind(),
            Function::UserDefined(function) => function.kind(),
        }
    }

    /// Whether calls can return different results for the same arguments.
    pub fn is_volatile(&self) -> bool {
        match self {
            Function::Builtin(function) => function.is_volatile(),
            Function::UserDefined(function) => function.is_volatile(),
        }
    }
}

impl PartialEq for Function {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Function::Builtin(a), Function::Builtin(b)) => a == b,
            (Function::UserDefined(a), Function::UserDefined(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for Function {}

impl Hash for Function {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Function::Builtin(function) => {
                0_u8.hash(state);
                function.hash(state);
            }
            Function::UserDefined(function) => {
                1_u8.hash(state);
                std::ptr::from_ref(Arc::as_ref(function))
                    .cast::<()>()
                    .hash(state);
            }
        }
    }
}

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}
