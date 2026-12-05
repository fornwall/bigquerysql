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
    Scalar,
    Aggregate,
    Analytic,
}

/// Whether a signature argument is required, optional, or repeated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgumentCardinality {
    Required,
    Optional,
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BuiltinArgumentNameKind {
    PositionalOnlyUnnamed,
    PositionalOnlyNamed(&'static str),
    NamedOnly(&'static str),
    PositionalOrNamed(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BuiltinArgumentType {
    Bool,
    Int32,
    Int64,
    Uint32,
    Uint64,
    Float32,
    Float64,
    Numeric,
    BigNumeric,
    String,
    Bytes,
    Json,
    Interval,
    Geography,
    Date,
    Timestamp,
    Time,
    Datetime,
    RangeDate,
    RangeTimestamp,
    RangeDatetime,
    DatePart,
    NormalizeMode,
    ArrayString,
    ArrayBytes,
    ArrayInt64,
    ArrayUint64,
    ArrayFloat64,
    ArrayNumeric,
    ArrayBigNumeric,
    ArrayJson,
    ArrayGeography,
    ArrayDate,
    ArrayTimestamp,
    ArrayInterval,
    ArrayRangeDate,
    ArrayRangeTimestamp,
    ArrayRangeDatetime,
    ArraySparseInt64,
    ArraySparseString,
    StructInt64Pair,
    StructUint64Pair,
    StructFloat64Pair,
    StructNumericPair,
    GeographyBoundingBox,
    GeographyRegionStats,
    StructKeysetChain,
    StructDlpKeyChain,
    ArrayTermCount,
    ArrayIndexValue,
    MlImageFloat64,
    MlImageInt64,
    ObjectRef,
    ArrayObjectRef,
    ArrayTfdvThreshold,
    MlSparse,
    AiGenerateString,
    AiGenerateBool,
    AiGenerateFloat64,
    AiGenerateInt64,
    AiTokenCount,
    ObjectReadUrl,
    ArrayObjectReadUrl,
    AiEmbedding,
    AiTranslateDetails,
    StructAny,
    Any1,
    Any2,
    ArrayAny1,
    ArrayAny2,
    ArrayAny3,
    ArrayAny4,
    RangeAny1,
    MeasureAny1,
    TopCountStruct,
    TopSumStruct,
    NearestNeighborsStruct,
    Arbitrary,
    ProductResult,
    LambdaAny1ToBool,
    RoundingMode,
    DifferentialPrivacyCountDistinctContributionBoundingStrategy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgumentCheck {
    Format,
    RawKeyType(usize),
    KeysetKeyType(usize),
    ProductBuiltin,
    Collate,
    Equality(&'static str),
    Ordering(&'static str),
    Grouping(&'static str),
    GreatestLeast,
    ArrayConcat,
    ArrayAgg,
    ArrayIsDistinct,
    DatePartTrunc,
    DatePartDiff,
    DatePartAddSub,
    DatePartTimeAddSub,
    DatePartLastDay,
    RangeBucket,
    RangeConstructor,
    RangeArgumentsMustBeTyped(&'static [usize]),
    GenerateDateArray,
    GenerateTimestampArray,
    ArrayElementEquality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecialArgumentFamily {
    DateAdd,
    DateDiff,
    DateTrunc,
    GenerateChronoArray,
    StringNormalize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowOrdering {
    Unsupported,
    Optional,
    Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSupport {
    pub ordering: WindowOrdering,
    pub framing: bool,
    pub null_handling: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum SafeErrorMode {
    BigQueryAllows,
    BigQueryRefuses,
    ResolverRefuses,
    Unreachable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionConstantExpressionSupport {
    NoOptionRefusal,
    Refused,
    RefusedWhenCollated,
    StatementOrClause,
    RequestStatementOrClause,
    RefusedOrRequestStatementOrClause,
    Unavailable,
    ArrayLiteralOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinConstantExpressionSupport {
    NoOptionRefusal,
    NoOptionRefusalAndColumnDefault,
    OptionRefused,
    OptionRefusedWhenCollated,
    OptionStatementOrClause,
    OptionRequestStatementOrClause,
    OptionRefusedOrRequestStatementOrClause,
    OptionUnavailable,
    OptionRefusedAndColumnDefault,
    OptionArrayLiteralOnlyAndColumnDefault,
}

impl BuiltinConstantExpressionSupport {
    pub(crate) const fn option(self) -> OptionConstantExpressionSupport {
        match self {
            BuiltinConstantExpressionSupport::NoOptionRefusal
            | BuiltinConstantExpressionSupport::NoOptionRefusalAndColumnDefault => {
                OptionConstantExpressionSupport::NoOptionRefusal
            }
            BuiltinConstantExpressionSupport::OptionRefused
            | BuiltinConstantExpressionSupport::OptionRefusedAndColumnDefault => {
                OptionConstantExpressionSupport::Refused
            }
            BuiltinConstantExpressionSupport::OptionRefusedWhenCollated => {
                OptionConstantExpressionSupport::RefusedWhenCollated
            }
            BuiltinConstantExpressionSupport::OptionStatementOrClause => {
                OptionConstantExpressionSupport::StatementOrClause
            }
            BuiltinConstantExpressionSupport::OptionRequestStatementOrClause => {
                OptionConstantExpressionSupport::RequestStatementOrClause
            }
            BuiltinConstantExpressionSupport::OptionRefusedOrRequestStatementOrClause => {
                OptionConstantExpressionSupport::RefusedOrRequestStatementOrClause
            }
            BuiltinConstantExpressionSupport::OptionUnavailable => {
                OptionConstantExpressionSupport::Unavailable
            }
            BuiltinConstantExpressionSupport::OptionArrayLiteralOnlyAndColumnDefault => {
                OptionConstantExpressionSupport::ArrayLiteralOnly
            }
        }
    }

    pub(crate) const fn allowed_in_column_default(self) -> bool {
        matches!(
            self,
            BuiltinConstantExpressionSupport::NoOptionRefusalAndColumnDefault
                | BuiltinConstantExpressionSupport::OptionRefusedAndColumnDefault
                | BuiltinConstantExpressionSupport::OptionArrayLiteralOnlyAndColumnDefault
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollationUse {
    Propagates,
    Operates,
    OperatesOnCaseComparands,
    Rejects,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollationPropagation {
    EveryArgument,
    NoArgument,
    FirstArgument,
    CaseResults,
    CaseWithValueResults,
}

/// The declared type of a user-defined function argument.
#[derive(Debug, Clone, PartialEq)]
pub enum UserDefinedArgumentType {
    Concrete(Type),
    /// Every argument declared this way unifies to one type, which the call then takes. Only a
    /// plain catalog function declares this: a routine's `ANY TYPE` is a templated SQL body.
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

/// The type, cardinality, and naming metadata for a user-defined function argument.
#[derive(Debug, Clone, PartialEq)]
pub struct UserDefinedArgumentInfo {
    pub name: Option<String>,
    pub ty: UserDefinedArgumentType,
    pub cardinality: ArgumentCardinality,
    pub is_not_aggregate: bool,
}

/// Argument metadata and result type for one user-defined function overload.
#[derive(Debug, Clone, PartialEq)]
pub struct UserDefinedFunctionSignature {
    pub arguments: Vec<UserDefinedArgumentInfo>,
    pub result_type: Type,
}

/// The clauses a plain catalog function accepts that BigQuery refuses on every routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogFunctionOptions {
    /// `None` refuses an OVER clause.
    pub window: Option<WindowSupport>,
    pub order_by_and_limit: bool,
}

/// A borrowed resolved function expression and its extracted aggregate expressions.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedFunctionBody<'a> {
    pub expr: &'a crate::resolved::Expr,
    pub aggregate_expression_list: &'a [crate::resolved::ComputedColumn],
}

/// A SQL template whose parameter and result types are resolved at each call.
#[derive(Debug, Clone, Copy)]
pub struct TemplatedFunctionBody<'a> {
    pub signature: &'a crate::resolved::ScalarFunctionSignature,
    pub source: &'a str,
    pub expression: &'a crate::ast::Expr,
    /// Owning project for relative routine names in persistent SQL bodies.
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

/// Catalog metadata for a user-defined function and, optionally, its resolved SQL body.
pub trait UserDefinedFunction: fmt::Debug + Send + Sync {
    /// Returns catalog naming policy for diagnostics without changing callable identity.
    fn name_options(&self) -> Option<UserDefinedFunctionNameOptions<'_>> {
        None
    }

    /// Returns the clauses of a plain catalog function. `None` marks a routine, which keeps
    /// BigQuery's refusals of OVER and of the aggregate call modifiers.
    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        None
    }

    /// Returns a parsed SQL body for a declaration containing `ANY TYPE`.
    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_>> {
        None
    }

    /// Retains catalog identity while attaching one call's resolved SQL body.
    fn specialize_sql_body(
        &self,
        _signature: UserDefinedFunctionSignature,
        _body: crate::resolved::Expr,
    ) -> crate::Result<Arc<dyn UserDefinedFunction>> {
        Err(crate::Error::unsupported(
            "specializing a catalog SQL function without a specialization implementation",
        ))
    }

    /// Returns the resolved SQL body when available for analysis of stored-body reads.
    fn resolved_body(&self) -> Option<ResolvedFunctionBody<'_>> {
        None
    }

    /// Identifies SQL declarations even when their bodies are unavailable to the catalog.
    fn is_sql_function(&self) -> bool {
        self.resolved_body().is_some() || self.templated_body().is_some()
    }

    /// Returns a SQL-body parameter's declared name, which may differ from its signature name.
    fn sql_parameter_name(&self, _index: usize) -> Option<&str> {
        None
    }

    /// Volatile calls never match one another and are never constant expressions. BigQuery
    /// treats no SQL or JavaScript function as volatile, whatever its body or determinism.
    fn is_volatile(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn std::any::Any;
    fn name_path(&self) -> &[String];
    fn kind(&self) -> FunctionKind;
    fn signatures(&self) -> &[UserDefinedFunctionSignature];
}

impl dyn UserDefinedFunction + '_ {
    pub(crate) fn sql_name(&self) -> String {
        let path = self.name_path().join(".");
        match self.name_options() {
            Some(options) => options.sql_name(&path),
            None => path,
        }
    }
}

/// Naming policy for diagnostic SQL names, supported signatures, and full diagnostic names.
#[derive(Debug, Clone, Copy)]
pub struct UserDefinedFunctionNameOptions<'a> {
    pub group: &'a str,
    pub uses_upper_case_sql_name: bool,
    pub sql_name_includes_group: bool,
}

impl UserDefinedFunctionNameOptions<'_> {
    pub(crate) fn full_name(self, path: &str) -> String {
        format!("{}:{path}", self.group)
    }

    pub(crate) fn sql_name(self, path: &str) -> String {
        let mut name = if self.sql_name_includes_group {
            self.full_name(path)
        } else {
            path.to_owned()
        };
        if self.uses_upper_case_sql_name {
            name.make_ascii_uppercase();
        }
        name
    }

    pub(crate) fn signature_name(self, path: &str) -> String {
        let mut name = path.to_owned();
        if self.uses_upper_case_sql_name {
            name.make_ascii_uppercase();
        }
        name
    }
}

/// The resolved identity of a builtin or catalog-provided function.
#[derive(Debug, Clone)]
pub enum Function {
    Builtin(BuiltinFunction),
    UserDefined(Arc<dyn UserDefinedFunction>),
}

impl Function {
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Function::Builtin(function) => Cow::Borrowed(function.registered_name()),
            Function::UserDefined(function) => Cow::Owned(function.name_path().join(".")),
        }
    }

    pub fn kind(&self) -> FunctionKind {
        match self {
            Function::Builtin(function) => function.kind(),
            Function::UserDefined(function) => function.kind(),
        }
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dispatch {
    Scalar,
    Aggregate,
    Operator,
    AnalyticOnly,
    AggregateOverOnly,
}

impl Dispatch {
    pub(crate) const fn kind(self) -> FunctionKind {
        match self {
            Dispatch::Scalar | Dispatch::Operator => FunctionKind::Scalar,
            Dispatch::Aggregate | Dispatch::AggregateOverOnly => FunctionKind::Aggregate,
            Dispatch::AnalyticOnly => FunctionKind::Analytic,
        }
    }
}
