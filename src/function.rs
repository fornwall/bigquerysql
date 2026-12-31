use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::resolved::visit::Node;
use crate::resolved::{ComputedColumn, Expr, FunctionSignature};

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
    /// Whether the window takes a `PARTITION BY`.
    pub partitioning: bool,
    /// Whether the window takes an `ORDER BY`.
    pub ordering: WindowOrdering,
    /// Whether the window takes a frame, by default the standard one.
    pub framing: bool,
    /// Whether the call takes `IGNORE NULLS` or `RESPECT NULLS`.
    pub null_handling: bool,
}

/// The analyzed body of a SQL function.
#[derive(Debug, Clone)]
pub struct ResolvedFunctionBody {
    /// The body's expression.
    pub expr: Expr,
    /// The aggregates of an aggregate function, which `expr` refers to by column.
    pub aggregate_expression_list: Vec<ComputedColumn>,
}

/// The parsed body of a SQL function with an `ANY TYPE` or `ANY TABLE` argument, analyzed for each
/// call.
#[derive(Debug, Clone, Copy)]
pub struct TemplatedFunctionBody<'a, Body = crate::ast::Expr> {
    /// The SQL text that the spans in `body` refer to.
    pub source: &'a str,
    /// The expression of a function, or the query of a table function.
    pub body: &'a Body,
    /// The project of a persistent function, for
    /// [`Catalog::table_path_in_project`](crate::Catalog::table_path_in_project).
    pub default_project: Option<&'a str>,
}

impl ResolvedFunctionBody {
    /// The aggregate expressions that the body computes, then its expression, which reads them.
    pub fn nodes(&self) -> impl DoubleEndedIterator<Item = Node<'_>> {
        let aggregates = self.aggregate_expression_list.iter();
        (aggregates.map(Node::ComputedColumn)).chain(std::iter::once(Node::Expr(&self.expr)))
    }
}

/// A function of a [`Catalog`](crate::Catalog), which dereferences to its definition.
pub trait UserDefinedFunction: std::any::Any + Send + Sync {
    /// What analysis reads of the function.
    fn definition(&self) -> &SimpleFunction;

    /// The parsed body of a SQL function with an `ANY TYPE` argument, analyzed again for each call.
    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        None
    }

    /// The function that a call to one with a [`templated_body`](Self::templated_body) resolves to:
    /// this one, with the definition `specialized`. The default is unsupported.
    fn specialize_sql_body(
        &self,
        _specialized: SimpleFunction,
    ) -> crate::Result<Arc<dyn UserDefinedFunction>> {
        Err(crate::Error::unsupported(
            "a call to a SQL function with an ANY TYPE argument whose catalog does not implement \
             specialize_sql_body",
        ))
    }
}

/// The name, the signature and the body of a user-defined function.
#[derive(Debug, Clone)]
pub struct SimpleFunction {
    /// The function's name, one element per dotted part.
    pub name_path: Vec<String>,
    /// Whether the function is scalar, aggregate or analytic.
    pub kind: FunctionKind,
    /// What calls are matched against, with the names that the body of a SQL function uses.
    pub signature: FunctionSignature,
    /// What some errors write before the name of a function not in SQL, as in `js:dataset.f`.
    pub group: Option<&'static str>,
    /// The `OVER` clause that a call may have; none for a function made by `CREATE FUNCTION`.
    pub window: Option<WindowSupport>,
    /// Whether it was made by `CREATE TEMP FUNCTION`; no view or function that stays may call it.
    pub is_temporary: bool,
    /// The analyzed body of a SQL function, which the rules on a query look through.
    pub resolved_body: Option<ResolvedFunctionBody>,
}

impl SimpleFunction {
    /// A stored SQL function without its body.
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        kind: FunctionKind,
        signature: FunctionSignature,
    ) -> Self {
        Self {
            name_path: name_path.into_iter().map(Into::into).collect(),
            kind,
            signature,
            group: None,
            window: None,
            is_temporary: false,
            resolved_body: None,
        }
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
            Function::UserDefined(function) => Cow::Owned(function.name_path.join(".")),
        }
    }

    /// The name a call used: that at `alias` in [`BuiltinFunction::aliases`], or the function's
    /// own.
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
            Function::UserDefined(function) => function.kind,
        }
    }

    /// Whether calls can return different results for the same arguments, like `RAND()`, and so
    /// never match one another or are constant. BigQuery treats no user-defined function so.
    pub fn is_volatile(&self) -> bool {
        matches!(self, Function::Builtin(function) if function.is_volatile())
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

/// Hashes a catalog function by its name alone.
impl Hash for Function {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Function::Builtin(function) => function.hash(state),
            Function::UserDefined(function) => function.name_path.hash(state),
        }
    }
}

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}
