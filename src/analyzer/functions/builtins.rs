use crate::analyzer::expr::special_args::SpecialArgumentFamily;
use crate::ascii;
use crate::bigquery::option_setting::OptionConstantExpressionSupport::{self, *};
use crate::function::{FunctionKind, WindowOrdering, WindowSupport};
use crate::lexer::keyword::str_lt;

use super::argument_check::ArgumentCheck;
use super::argument_type::BuiltinArgumentType;
use super::collation::{
    CollationPropagation::{self, *},
    CollationUse::{self, *},
};
use super::constraint::{ArgConstraint, Comparability};
use super::signature::{
    BIGQUERY_CALL, CALL, Constraint, DIFFERENTIAL_PRIVACY, DREMEL_CALL, DefaultArgument, INFIX,
    NoMatch, OPERATOR, Param, Render, Signature, Sql, named_opt, opt, pos_named, pos_or_named, rep,
    req, sig,
};
use SafeErrorMode::{Allowed, RejectedByResolver};
use ScriptEvaluation::{Deferred, Fold, Unsupported};

/// Whether a builtin accepts the `SAFE.` prefix, and where a rejection is reported.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SafeErrorMode {
    Allowed,
    /// Rejected after resolution: "SAFE with function ... not supported".
    RejectedAfterResolution,
    /// Rejected at the call: "Function ... does not support SAFE error mode".
    RejectedByResolver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dispatch {
    Scalar,
    Aggregate,
    Operator,
    AnalyticOnly,
    AggregateOverOnly,
}

/// How a script's dry run treats a call in an expression it evaluates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptEvaluation {
    Fold,
    Deferred,
    Unsupported,
}

/// What the registry records about a builtin; a row gives the fields that differ from
/// [`Builtin::new`].
pub(crate) struct Builtin {
    name: &'static str,
    dispatch: Dispatch,
    pub(crate) aliases: &'static [&'static str],
    pub(super) signatures: &'static [Signature],
    /// Signatures only the message for a call that matches none lists.
    pub(super) report_signatures: &'static [Signature],
    pub(super) sql: Sql,
    pub(crate) constant_expression: OptionConstantExpressionSupport,
    /// Whether a column's `DEFAULT` expression may call the function.
    pub(crate) column_default: bool,
    safe: SafeErrorMode,
    /// Whether the message that rejects `SAFE.` writes the name with its group.
    pub(crate) safe_qualified_name: bool,
    /// `None` when `dispatch` and `constant_expression` decide it.
    script_evaluation: Option<ScriptEvaluation>,
    window: Option<WindowSupport>,
    /// Whether arguments may be coerced to a parameter's type.
    pub(super) coercible: bool,
    pub(in crate::analyzer) distinct: bool,
    /// Whether `DISTINCT` is rejected for the aggregate by its name alone, before its argument
    /// types are checked.
    pub(in crate::analyzer) rejects_distinct_by_name: bool,
    match_row_number_order: bool,
    order_by_arguments: bool,
    pub(in crate::analyzer) having_modifier: bool,
    pub(in crate::analyzer) where_modifier: bool,
    pub(in crate::analyzer) group_by_modifier: bool,
    /// Checks the arguments before a signature is matched.
    pub(super) pre: Option<ArgumentCheck>,
    /// Checks the coerced arguments before their parameters' constraints.
    pub(super) post: Option<ArgumentCheck>,
    /// Checks the coerced arguments after their parameters' constraints.
    pub(super) final_check: Option<ArgumentCheck>,
    pub(super) collation: CollationUse,
    pub(super) collation_propagation: CollationPropagation,
    /// Whether the result is an array of the elements whose collation the arguments carry.
    pub(super) wraps_array_result: bool,
    /// The arguments whose element collation counts, not the array's.
    pub(super) array_element_arguments: &'static [usize],
    volatile: bool,
    /// Whether "Did you mean" may name the function; it never names an internal one.
    pub(super) suggestible: bool,
    pub(in crate::analyzer) special_args: Option<SpecialArgumentFamily>,
}

impl Builtin {
    const fn new(name: &'static str, aliases: &'static [&'static str], dispatch: Dispatch) -> Self {
        Builtin {
            name,
            dispatch,
            aliases,
            signatures: &[],
            report_signatures: &[],
            sql: CALL,
            constant_expression: Evaluated,
            column_default: false,
            safe: SafeErrorMode::RejectedAfterResolution,
            safe_qualified_name: false,
            script_evaluation: None,
            window: None,
            coercible: true,
            distinct: true,
            rejects_distinct_by_name: false,
            match_row_number_order: false,
            order_by_arguments: false,
            having_modifier: true,
            where_modifier: true,
            group_by_modifier: true,
            pre: None,
            post: None,
            final_check: None,
            collation: Propagates,
            collation_propagation: EveryArgument,
            wraps_array_result: false,
            array_element_arguments: &[],
            volatile: false,
            suggestible: true,
            special_args: None,
        }
    }
}

macro_rules! builtin_functions {
    ($($variant:ident => $name:literal $(| $alias:literal)* = $dispatch:ident {
        $($field:ident: $value:expr),* $(,)?
    }),+ $(,)?) => {
        /// A BigQuery builtin function or operator, as the resolved tree names it.
        ///
        /// Operators and other syntax that resolves to a function call, such as `+`,
        /// `CASE` or `IS NULL`, are internal functions whose names start with `$`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BuiltinFunction {
            $(
                #[doc = concat!("`", $name, "`.")]
                $variant
            ),+
        }

        impl BuiltinFunction {
            /// Every builtin function, in registry order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }

        static BUILTINS: [Builtin; BuiltinFunction::ALL.len()] = [$(Builtin {
            $($field: const { $value },)*
            ..Builtin::new($name, &[$($alias),*], Dispatch::$dispatch)
        }),+];

        /// Every name and alias with its function, sorted.
        static NAMES: &[(&str, BuiltinFunction)] = &{
            let mut names = [$(
                ($name, BuiltinFunction::$variant),
                $(($alias, BuiltinFunction::$variant),)*
            )+];
            let mut at = 1;
            while at < names.len() {
                let mut insertion = at;
                while insertion > 0 && str_lt(names[insertion].0, names[insertion - 1].0) {
                    names.swap(insertion - 1, insertion);
                    insertion -= 1;
                }
                at += 1;
            }
            names
        };
    };
}

const _: () = {
    let mut at = 0;
    while at < NAMES.len() {
        let name = NAMES[at].0.as_bytes();
        let mut byte = 0;
        while byte < name.len() {
            assert!(name[byte].is_ascii() && !name[byte].is_ascii_uppercase());
            byte += 1;
        }
        assert!(
            at == 0 || str_lt(NAMES[at - 1].0, NAMES[at].0),
            "a builtin name or alias is registered twice"
        );
        at += 1;
    }
};

impl BuiltinFunction {
    pub(crate) const fn definition(self) -> &'static Builtin {
        &BUILTINS[self as usize]
    }

    /// The lower-case registered name, such as `count`, `net.host` or `$add`.
    pub const fn name(self) -> &'static str {
        self.definition().name
    }

    /// Whether the function is scalar, aggregate or analytic-only.
    pub const fn kind(self) -> FunctionKind {
        match self.dispatch() {
            Dispatch::Scalar | Dispatch::Operator => FunctionKind::Scalar,
            Dispatch::Aggregate | Dispatch::AggregateOverOnly => FunctionKind::Aggregate,
            Dispatch::AnalyticOnly => FunctionKind::Analytic,
        }
    }

    /// The upper-case name error messages use, such as `COUNT`; an internal
    /// function uses its SQL spelling, such as `+` or `CASE`.
    pub fn sql_name(self) -> String {
        self.sql().sql_name(self.name())
    }

    /// The `OVER` clause the function accepts; `None` if it cannot be called
    /// as a window function.
    pub const fn window(self) -> Option<WindowSupport> {
        self.definition().window
    }

    /// Whether the aggregate, inside `MATCH_RECOGNIZE`, orders its input by
    /// match row number, as `FIRST` and `LAST` do.
    pub const fn orders_by_match_row_number(self) -> bool {
        self.definition().match_row_number_order
    }

    /// Whether the aggregate accepts `ORDER BY` and `LIMIT` inside its
    /// argument list, as `ARRAY_AGG` and `STRING_AGG` do.
    pub const fn supports_order_by_arguments(self) -> bool {
        self.definition().order_by_arguments
    }

    /// Whether BigQuery accepts the function with a `SAFE.` prefix.
    pub const fn bigquery_allows_safe_prefix(self) -> bool {
        matches!(self.definition().safe, Allowed)
    }

    pub(in crate::analyzer) const fn resolver_rejects_safe_prefix(self) -> bool {
        matches!(self.definition().safe, RejectedByResolver)
    }

    /// Whether the function can return a different result for the same
    /// arguments, such as `RAND` or `CURRENT_TIMESTAMP`.
    pub const fn is_volatile(self) -> bool {
        self.definition().volatile
    }

    /// Whether a call of this function may write `DISTINCT`, as `COUNT(DISTINCT x)` does.
    /// Only aggregate functions take it, and not all of them: `CORR`, `COVAR_POP`,
    /// `COVAR_SAMP` and `GROUPING` are among those that do not. A call that may write it
    /// still needs arguments BigQuery can group.
    pub const fn allows_distinct(self) -> bool {
        let definition = self.definition();
        matches!(self.kind(), FunctionKind::Aggregate)
            && definition.distinct
            && !definition.rejects_distinct_by_name
    }

    pub(in crate::analyzer) const fn dispatch(self) -> Dispatch {
        self.definition().dispatch
    }

    pub(super) const fn signatures(self) -> &'static [Signature] {
        self.definition().signatures
    }

    pub(super) const fn sql(self) -> &'static Sql {
        &self.definition().sql
    }

    pub(crate) fn script_evaluation(self, args: &[crate::resolved::Expr]) -> ScriptEvaluation {
        use crate::Type;

        let definition = self.definition();
        if let Some(evaluation) = definition.script_evaluation {
            return evaluation;
        }
        let folds = matches!(self.kind(), FunctionKind::Scalar)
            && matches!(
                definition.constant_expression,
                Evaluated | RejectedWhenCollated | ArrayLiteralOnly
            )
            && (self != Self::RangeBucket
                || args.first().is_some_and(|point| {
                    point.ty().is_numeric()
                        || matches!(
                            point.ty(),
                            Type::Bool
                                | Type::String
                                | Type::Bytes
                                | Type::Date
                                | Type::Datetime
                                | Type::Time
                                | Type::Timestamp
                        )
                }));
        if folds { Fold } else { Deferred }
    }

    pub(crate) fn written_alias(self, written: &str) -> crate::resolved::WrittenAlias {
        use crate::resolved::WrittenAlias;

        let written = ascii::lower(written);
        self.definition()
            .aliases
            .iter()
            .position(|alias| *alias == written.as_str())
            .map_or(WrittenAlias::Canonical, |at| WrittenAlias::Alias(at as u8))
    }

    /// Finds the function with this exact lower-case name or alias.
    fn by_name(name: &str) -> Option<Self> {
        let at = NAMES
            .binary_search_by(|(registered, _)| (*registered).cmp(name))
            .ok()?;
        Some(NAMES[at].1)
    }

    /// Finds the function a call names, ignoring case: a single-part name also matches
    /// aliases, a multi-part name such as `net.host` must match exactly. Internal
    /// functions are included.
    pub fn lookup(path: &[&str]) -> Option<Self> {
        match path {
            [name] => Self::by_name(ascii::lower(name).as_str()),
            _ => Self::by_name(ascii::lower(&path.join(".")).as_str()),
        }
    }

    /// Finds the callable function named `name` or an alias of it, ignoring case;
    /// internal functions are excluded.
    pub fn lookup_by_name_or_alias(name: &str) -> Option<Self> {
        Self::by_name(ascii::lower(name).as_str()).filter(|function| !function.is_internal())
    }

    fn resolvable(name: &str) -> Option<Self> {
        Self::by_name(name)
            .or_else(|| Self::lookup_by_name_or_alias(name))
            .filter(|function| function.is_resolvable())
    }

    pub(crate) const fn registered_name(self) -> &'static str {
        match self {
            Self::Agg => "AGG",
            _ => self.name(),
        }
    }

    pub(in crate::analyzer) fn null_handling_error_name(self, written: &str) -> String {
        match self {
            Self::Agg => self.registered_name().to_owned(),
            _ => crate::function::bare_function_name(written).to_ascii_lowercase(),
        }
    }

    /// The registered name without its group, such as `host` for `net.host`.
    pub fn bare_name(self) -> &'static str {
        crate::function::bare_function_name(self.name())
    }

    /// The group a dotted name belongs to, such as `net` for `net.host`.
    pub fn name_group(self) -> Option<&'static str> {
        self.name().rsplit_once('.').map(|(group, _)| group)
    }

    /// Whether the function exists only as the resolution of an operator or other
    /// syntax, and cannot be called by name.
    pub const fn is_internal(self) -> bool {
        matches!(self.name().as_bytes(), [b'$', ..])
    }

    /// Whether the function has signatures; a call to a function without any is
    /// reported as `Function not found`, as BigQuery does for a GoogleSQL builtin it
    /// lacks.
    pub const fn is_resolvable(self) -> bool {
        !self.signatures().is_empty()
    }

    pub(in crate::analyzer) const fn is_scalar_call(self) -> bool {
        self.is_resolvable() && matches!(self.dispatch(), Dispatch::Scalar)
    }

    pub(in crate::analyzer) const fn is_aggregate_call(self) -> bool {
        self.is_resolvable() && matches!(self.dispatch(), Dispatch::Aggregate)
    }

    pub(super) fn scalar_call(name: &str) -> Option<Self> {
        Self::resolvable(name).filter(|function| function.is_scalar_call())
    }

    pub(super) fn aggregate_call(name: &str) -> Option<Self> {
        Self::resolvable(name).filter(|function| function.is_aggregate_call())
    }

    pub(super) fn over_only_call(name: &str) -> Option<Self> {
        Self::resolvable(name).filter(|function| {
            matches!(
                function.dispatch(),
                Dispatch::AnalyticOnly | Dispatch::AggregateOverOnly
            )
        })
    }

    pub(super) fn operator(name: &str) -> Option<Self> {
        Self::by_name(name).filter(|function| matches!(function.dispatch(), Dispatch::Operator))
    }
}

const LITERAL_OR_PARAMETER: ArgConstraint = ArgConstraint {
    not_aggregate: true,
    ..ArgConstraint::NONE
};

const JSON_STRIP_NULLS_FLAG: ArgConstraint = ArgConstraint {
    allow_catalog_constant: true,
    ..LITERAL_OR_PARAMETER
};

const NON_NULL: ArgConstraint = ArgConstraint {
    non_null: true,
    ..ArgConstraint::NONE
};

const NON_NULL_NON_AGGREGATE: ArgConstraint = ArgConstraint {
    not_aggregate: true,
    ..NON_NULL
};

const CONSTANT_EXPRESSION: ArgConstraint = ArgConstraint {
    must_be_constant_expression: true,
    ..ArgConstraint::NONE
};

const NON_NULL_CONSTANT_EXPRESSION: ArgConstraint = ArgConstraint {
    non_null: true,
    ..CONSTANT_EXPRESSION
};

const ANALYSIS_TIME_CONSTANT: ArgConstraint = ArgConstraint {
    analysis_time_constant: true,
    ..ArgConstraint::NONE
};

const COMPARABLE: ArgConstraint = ArgConstraint {
    must_support: Some(Comparability::Ordering),
    ..ArgConstraint::NONE
};

const SUPPORTS_GROUPING: ArgConstraint = ArgConstraint {
    must_support: Some(Comparability::Grouping),
    ..ArgConstraint::NONE
};

const NOT_AGGREGATE_NON_NEGATIVE: ArgConstraint = ArgConstraint {
    min: Some(0),
    ..NON_NULL_NON_AGGREGATE
};

const NOT_AGGREGATE_POSITIVE: ArgConstraint = ArgConstraint {
    min: Some(1),
    ..NON_NULL_NON_AGGREGATE
};

const PERCENTILE: ArgConstraint = ArgConstraint {
    min: Some(0),
    max: Some(1),
    ..NON_NULL_NON_AGGREGATE
};

const HLL_PRECISION: ArgConstraint = ArgConstraint {
    min: Some(10),
    max: Some(24),
    ..NON_NULL_NON_AGGREGATE
};

const KLL_QUANTILE_COUNT: ArgConstraint = ArgConstraint {
    min: Some(1),
    ..NON_NULL
};

const KLL_PHI: ArgConstraint = ArgConstraint {
    min: Some(0),
    max: Some(1),
    ..NON_NULL
};

const ML_QUANTILE_BUCKET_COUNT: ArgConstraint = ArgConstraint {
    min: Some(2),
    max: Some(10_000),
    ..NON_NULL_NON_AGGREGATE
};

const ML_VOCABULARY_LIMIT: ArgConstraint = ArgConstraint {
    max: Some(1_048_576),
    ..NON_NULL_NON_AGGREGATE
};

const ML_EXPANSION_DEGREE: ArgConstraint = ArgConstraint {
    min: Some(2),
    max: Some(4),
    ..NON_NULL_NON_AGGREGATE
};

const TF_IDF_VOCABULARY_SIZE: ArgConstraint = ArgConstraint {
    min: Some(1),
    max: Some(1_048_576),
    ..NON_NULL_NON_AGGREGATE
};

const UNORDERED_WINDOW: WindowSupport = WindowSupport {
    ordering: WindowOrdering::Unsupported,
    framing: false,
    null_handling: false,
};

const OPTIONALLY_ORDERED_WINDOW: WindowSupport = WindowSupport {
    ordering: WindowOrdering::Optional,
    ..UNORDERED_WINDOW
};

const ORDERED_WINDOW: WindowSupport = WindowSupport {
    ordering: WindowOrdering::Required,
    ..UNORDERED_WINDOW
};

const VALUE_WINDOW: WindowSupport = WindowSupport {
    ordering: WindowOrdering::Required,
    framing: true,
    null_handling: true,
};

const AGGREGATE_WINDOW: WindowSupport = WindowSupport {
    framing: true,
    ..OPTIONALLY_ORDERED_WINDOW
};

const ENCRYPT: &[Signature] = &[
    sig!([Bytes, String, String] -> Bytes),
    sig!([Bytes, Bytes, Bytes] -> Bytes),
    sig!([StructKeysetChain, String, String] -> Bytes),
    sig!([StructKeysetChain, Bytes, Bytes] -> Bytes),
];

const DECRYPT_STRING: &[Signature] = &[
    sig!([Bytes, Bytes, String] -> String),
    sig!([StructKeysetChain, Bytes, String] -> String),
];

const DECRYPT_BYTES: &[Signature] = &[
    sig!([Bytes, Bytes, Bytes] -> Bytes),
    sig!([StructKeysetChain, Bytes, Bytes] -> Bytes),
];

const FPE: &[Signature] = &[sig!([req(Bytes), req(ArrayInt64), opt(Bytes)] -> ArrayInt64)];

const DLP_CRYPT: &[Signature] = &[sig!([
    req(StructDlpKeyChain),
    req(String),
    req(String),
    opt(String),
] -> String)];

const AI_GENERATE_SCALAR: &[Signature] = &[sig!([
    pos_or_named(Arbitrary, "prompt").required(),
    named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
    named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
    named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
    named_opt(String, "request_type").constrained(&LITERAL_OR_PARAMETER),
] -> ComputedResult)];

const DECIMAL_UNARY: &[Signature] = &[
    sig!([Float64] -> Float64),
    sig!([Numeric] -> Numeric, Numeric),
    sig!([BigNumeric] -> BigNumeric, BigNumeric),
];

const TRIM_LIKE: &[Signature] = &[
    sig!([req(String), opt(String)] -> String),
    sig!([Bytes, Bytes] -> Bytes),
];

const PAD: &[Signature] = &[
    sig!([req(String), req(Int64), opt(String)] -> String),
    sig!([req(Bytes), req(Int64), opt(Bytes)] -> Bytes),
];

const VALUE_AND_COUNT: &[Signature] = &[
    sig!([String, Int64] -> String),
    sig!([Bytes, Int64] -> Bytes),
];

const DIGEST: &[Signature] = &[sig!([Bytes] -> Bytes), sig!([String] -> Bytes)];

const DIV_MOD: &[Signature] = &[
    sig!([Int64, Int64] -> Int64),
    sig!([Numeric, Numeric] -> Numeric, Numeric),
    sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
];

const BUCKET_DATE: Signature = sig!([req(Date), req(Interval), opt(Date)] -> Date);
const BUCKET_DATETIME: Signature = sig!([req(Datetime), req(Interval), opt(Datetime)] -> Datetime);
const BUCKET_TIMESTAMP: Signature =
    sig!([req(Timestamp), req(Interval), opt(Timestamp)] -> Timestamp);
const ALIAS_BUCKET_DATE: Signature =
    sig!([req(Date), req(Interval), opt(Date)] -> Date, NoLiteralOrParameterStringAt(&[0, 2]));
const ALIAS_BUCKET_DATETIME: Signature = sig!(
    [req(Datetime), req(Interval), opt(Datetime)] -> Datetime,
    NoLiteralOrParameterStringAt(&[0, 2])
);
const ALIAS_BUCKET_TIMESTAMP: Signature = sig!(
    [req(Timestamp), req(Interval), opt(Timestamp)] -> Timestamp,
    NoLiteralOrParameterStringAt(&[0, 2])
);

const BY_EXTREME: &[Signature] = &[sig!([req(Any1), req(Any2).constrained(&COMPARABLE)] -> Any1)];

const BIVARIATE_STATISTIC: &[Signature] = &[
    sig!([Numeric, Numeric] -> Float64, Numeric),
    sig!([BigNumeric, BigNumeric] -> Float64, BigNumeric),
    sig!([Float64, Float64] -> Float64),
];

const UNARY_STATISTIC: &[Signature] = &[
    sig!([Numeric] -> Float64, Numeric),
    sig!([BigNumeric] -> Float64, BigNumeric),
    sig!([Float64] -> Float64),
];

const DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW: &[Signature] = &[sig!([
    req(Float64),
    named_opt(StructFloat64Pair, "contribution_bounds_per_row").constrained(&LITERAL_OR_PARAMETER),
] -> Float64)];

const DIFFERENTIAL_PRIVACY_REPORT_FORMAT: Param =
    named_opt(BuiltinArgumentType::String, "report_format").required();

const BITWISE_BINARY: &[Signature] =
    &[sig!([Int64, Int64] -> Int64), sig!([Bytes, Bytes] -> Bytes)];

const BITWISE_SHIFT: &[Signature] = &[sig!([Int64, Int64] -> Int64), sig!([Bytes, Int64] -> Bytes)];

const LIKE_EXPR_LIST: &[Signature] = &[
    sig!([req(String), rep(String)] -> Bool),
    sig!([req(Bytes), rep(Bytes)] -> Bool),
];

const LIKE_EXPR_ARRAY: &[Signature] = &[
    sig!([String, ArrayString] -> Bool),
    sig!([Bytes, ArrayBytes] -> Bool),
];

const ARRAY_SEARCH_PAIR_TO_BOOL: &[Signature] = &[sig!([
    pos_named(ArrayAny1, "array_to_search"),
    pos_named(ArrayAny1, "search_values"),
] -> Bool)];

const TEXT_TO_INT64: &[Signature] = &[sig!([String] -> Int64), sig!([Bytes] -> Int64)];

const VECTOR_DISTANCE: &[Signature] = &[
    sig!([ArrayFloat64, ArrayFloat64] -> Float64),
    sig!([ArraySparseInt64, ArraySparseInt64] -> Float64),
    sig!([ArraySparseString, ArraySparseString] -> Float64),
];

const TEMPORAL_SHIFT_DATE_FIRST: &[Signature] = &[
    sig!([Date, Int64, DatePart] -> Date),
    sig!([Datetime, Int64, DatePart] -> Datetime, NoLiteralOrParameterStringAt(&[0])),
    sig!([Timestamp, Int64, DatePart] -> Timestamp, NoLiteralOrParameterStringAt(&[0])),
];

const TEMPORAL_SHIFT_DATETIME_FIRST: &[Signature] = &[
    sig!([Datetime, Int64, DatePart] -> Datetime),
    sig!([Timestamp, Int64, DatePart] -> Timestamp, NoLiteralOrParameterStringAt(&[0])),
];

const TEXT_PAIR_TO_BOOL: &[Signature] =
    &[sig!([String, String] -> Bool), sig!([Bytes, Bytes] -> Bool)];

const LITERAL_OR_PARAMETER_INT64_TO_BOOL: &[Signature] = &[sig!([
    req(Int64).constrained(&LITERAL_OR_PARAMETER),
] -> Bool)];

const JSON_PATH_TO_SAME_TYPE: &[Signature] = &[
    sig!([req(String), req(String).constrained(&CONSTANT_EXPRESSION)] -> String),
    sig!([req(Json), req(String).constrained(&CONSTANT_EXPRESSION)] -> Json),
];

const JSON_PATH_TO_SAME_TYPE_ARRAY: &[Signature] = &[
    sig!([req(String), opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString),
    sig!([req(Json), opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayJson),
];

const JSON_PATH_TO_STRING: &[Signature] = &[
    sig!([req(String), opt(String).constrained(&CONSTANT_EXPRESSION)] -> String),
    sig!([req(Json), opt(String).constrained(&CONSTANT_EXPRESSION)] -> String),
];

const JSON_PATH_TO_STRING_ARRAY: &[Signature] = &[
    sig!([req(String), opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString),
    sig!([req(Json), opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString),
];

const OFFSET_WITH_DEFAULT: &[Signature] = &[sig!([
    req(Any1),
    opt(Int64).constrained(&NON_NULL_NON_AGGREGATE),
    opt(Any1),
] -> Any1)];

const TEXT_TO_SAME_TYPE: &[Signature] = &[sig!([String] -> String), sig!([Bytes] -> Bytes)];

const DECIMAL_BINARY: &[Signature] = &[
    sig!([Float64, Float64] -> Float64),
    sig!([Numeric, Numeric] -> Numeric, Numeric),
    sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
];

const TEXT_TRIPLE_TO_SAME_TYPE: &[Signature] = &[
    sig!([String, String, String] -> String),
    sig!([Bytes, Bytes, Bytes] -> Bytes),
];

const ARITHMETIC_BINARY: &[Signature] = &[
    sig!([Int64, Int64] -> Int64),
    sig!([Float64, Float64] -> Float64, FloatingPoint),
    sig!([Numeric, Numeric] -> Numeric, Numeric),
    sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
];

const TEMPORAL_SHIFT_TIMESTAMP_FIRST: &[Signature] = &[
    sig!([Timestamp, Int64, DatePart] -> Timestamp),
    sig!([Datetime, Int64, DatePart] -> Datetime, NoLiteralOrParameterStringAt(&[0])),
];

const GEOGRAPHY_PAIR_MEASURE: &[Signature] = &[sig!([
    req(Geography),
    req(Geography),
    opt(Bool),
] -> Float64)];

const GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY: &[Signature] = &[
    sig!([Geography, Geography] -> Geography),
    sig!([ArrayGeography] -> Geography),
];

const INT64_OR_TIMESTAMP_TO_TIMESTAMP: &[Signature] = &[
    sig!([Int64] -> Timestamp),
    sig!([Timestamp] -> Timestamp, NoStringLiterals),
];

const ML_ARRAY_ENCODER: &[Signature] = &[sig!([
    req(ArrayString),
    opt(Int64).constrained(&ML_VOCABULARY_LIMIT),
    opt(Int64).constrained(&NON_NULL_NON_AGGREGATE),
] -> MlSparse)];

const ML_STRUCT_EXPANSION: &[Signature] = &[sig!([
    req(StructAny),
    opt(Int64).constrained(&ML_EXPANSION_DEGREE),
] -> ComputedResult)];

builtin_functions! {
    Abs => "abs" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([Int64] -> Int64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric),
            sig!([BigNumeric] -> BigNumeric),
        ],
    },
    Acos => "acos" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Acosh => "acosh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Agg => "agg" = Aggregate {
        safe: RejectedByResolver,
        distinct: false,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: &[sig!([MeasureAny1] -> Any1)],
    },
    AllDifferent => "all_different" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        pre: Some(ArgumentCheck::MinimumArguments(2)),
        suggestible: false,
        signatures: &[sig!([rep(GraphElement)] -> Bool)],
    },
    AnyValue => "any_value" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Any1] -> Any1)],
    },
    ApproxCountDistinct => "approx_count_distinct" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        collation: Operates,
        signatures: &[sig!([req(Any1).constrained(&SUPPORTS_GROUPING)] -> Int64)],
    },
    ApproxQuantiles => "approx_quantiles" = Aggregate {
        window: Some(WindowSupport { null_handling: true, ..AGGREGATE_WINDOW }),
        collation: Rejects,
        signatures: &[sig!([
            req(Any1).constrained(&COMPARABLE),
            req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
        ] -> ArrayAny1)],
    },
    ApproxTopCount => "approx_top_count" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        collation: Rejects,
        signatures: &[sig!([
            req(Any1).constrained(&SUPPORTS_GROUPING),
            req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
        ] -> TopCountStruct)],
    },
    ApproxTopSum => "approx_top_sum" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        collation: Rejects,
        signatures: &[
            sig!([
                req(Any1).constrained(&SUPPORTS_GROUPING),
                req(Int64),
                req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
            ] -> TopSumStruct),
            sig!([
                req(Any1).constrained(&SUPPORTS_GROUPING),
                req(Float64),
                req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
            ] -> TopSumStruct),
            sig!([
                req(Any1).constrained(&SUPPORTS_GROUPING),
                req(Numeric),
                req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
            ] -> TopSumStruct, Numeric),
            sig!([
                req(Any1).constrained(&SUPPORTS_GROUPING),
                req(BigNumeric),
                req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
            ] -> TopSumStruct, BigNumeric),
        ],
    },
    ArrayAgg => "array_agg" = Aggregate {
        window: Some(WindowSupport { null_handling: true, ..AGGREGATE_WINDOW }),
        order_by_arguments: true,
        pre: Some(ArgumentCheck::ArrayAgg),
        wraps_array_result: true,
        signatures: &[sig!([Any1] -> ArrayAny1)],
    },
    ArrayConcat => "array_concat" = Scalar {
        pre: Some(ArgumentCheck::ArrayConcat),
        signatures: &[sig!([req(ArrayAny1), rep(ArrayAny1)] -> ArrayAny1)],
    },
    ArrayConcatAgg => "array_concat_agg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        order_by_arguments: true,
        pre: Some(ArgumentCheck::ArrayConcat),
        signatures: &[sig!([ArrayAny1] -> ArrayAny1)],
    },
    ArrayFirst => "array_first" = Scalar {
        constant_expression: RequestStatementOrClause,
        array_element_arguments: &[0],
        signatures: &[sig!([pos_named(ArrayAny1, "input_array")] -> Any1)],
    },
    ArrayFirstN => "array_first_n" = Scalar {
        constant_expression: RequestStatementOrClause,
        wraps_array_result: true,
        signatures: &[sig!([ArrayAny1, Int64] -> ArrayAny1)],
    },
    ArrayIncludes => "array_includes" = Scalar {
        constant_expression: RequestStatementOrClause,
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        post: Some(ArgumentCheck::ArrayElementEquality),
        collation: Operates,
        array_element_arguments: &[0],
        signatures: &[
            sig!([
                pos_named(ArrayAny1, "array_to_search"),
                pos_named(Any1, "search_value"),
            ] -> Bool),
            sig!([
                pos_named(ArrayAny1, "array_to_search"),
                pos_named(LambdaAny1ToBool, "condition"),
            ] -> Bool),
        ],
    },
    ArrayIncludesAll => "array_includes_all" = Scalar {
        constant_expression: RejectedOrRequestStatementOrClause,
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        post: Some(ArgumentCheck::ArrayElementEquality),
        collation: Operates,
        array_element_arguments: &[0, 1],
        signatures: ARRAY_SEARCH_PAIR_TO_BOOL,
    },
    ArrayIncludesAny => "array_includes_any" = Scalar {
        constant_expression: RejectedOrRequestStatementOrClause,
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        post: Some(ArgumentCheck::ArrayElementEquality),
        collation: Operates,
        array_element_arguments: &[0, 1],
        signatures: ARRAY_SEARCH_PAIR_TO_BOOL,
    },
    ArrayIsDistinct => "array_is_distinct" = Scalar {
        pre: Some(ArgumentCheck::ArrayIsDistinct),
        signatures: &[sig!([ArrayAny1] -> Bool)],
    },
    ArrayLast => "array_last" = Scalar {
        constant_expression: RequestStatementOrClause,
        array_element_arguments: &[0],
        signatures: &[sig!([pos_named(ArrayAny1, "input_array")] -> Any1)],
    },
    ArrayLength => "array_length" = Scalar { signatures: &[sig!([ArrayAny1] -> Int64)] },
    ArrayReverse => "array_reverse" = Scalar { signatures: &[sig!([ArrayAny1] -> ArrayAny1)] },
    ArraySlice => "array_slice" = Scalar {
        constant_expression: RequestStatementOrClause,
        signatures: &[sig!([
            pos_named(ArrayAny1, "array_to_slice"),
            pos_named(Int64, "start_offset"),
            pos_named(Int64, "end_offset"),
        ] -> ArrayAny1)],
    },
    ArrayToString => "array_to_string" = Scalar {
        constant_expression: Rejected,
        array_element_arguments: &[0],
        signatures: &[
            sig!([req(ArrayString), req(String), opt(String)] -> String),
            sig!([req(ArrayBytes), req(Bytes), opt(Bytes)] -> Bytes),
        ],
    },
    ArrayTransform => "array_transform" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        signatures: &[sig!([ArrayAny1, LambdaAny1ToAny2] -> ArrayAny2)],
    },
    Ascii => "ascii" = Scalar { safe: Allowed, signatures: TEXT_TO_INT64 },
    Asin => "asin" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Asinh => "asinh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Atan => "atan" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Atan2 => "atan2" = Scalar { safe: Allowed, signatures: &[sig!([Float64, Float64] -> Float64)] },
    Atanh => "atanh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Avg => "avg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[
            sig!([Int64] -> Float64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Interval] -> Interval),
        ],
    },
    BagOfWords => "bag_of_words" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        wraps_array_result: true,
        signatures: &[sig!([ArrayString] -> ArrayTermCount)],
    },
    BitAnd => "bit_and" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Int64] -> Int64)],
    },
    BitCount => "bit_count" = Scalar {
        signatures: &[sig!([Int64] -> Int64), sig!([Bytes] -> Int64)],
    },
    BitOr => "bit_or" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Int64] -> Int64)],
    },
    BitXor => "bit_xor" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Int64] -> Int64)],
    },
    Bool => "bool" = Scalar { safe: Allowed, signatures: &[sig!([Json] -> Bool)] },
    ByteLength => "byte_length" | "octet_length" = Scalar { signatures: TEXT_TO_INT64 },
    Cbrt => "cbrt" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    Ceil => "ceil" | "ceiling" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    CharLength => "char_length" | "character_length" = Scalar {
        signatures: &[sig!([String] -> Int64)],
    },
    Chr => "chr" = Scalar { safe: Allowed, signatures: &[sig!([Int64] -> String)] },
    Classifier => "classifier" = Scalar { script_evaluation: Some(Unsupported) },
    Coalesce => "coalesce" = Scalar { signatures: &[sig!([rep(Any1)] -> Any1)] },
    CodePointsToBytes => "code_points_to_bytes" = Scalar {
        safe: Allowed,
        signatures: &[sig!([ArrayInt64] -> Bytes)],
    },
    CodePointsToString => "code_points_to_string" = Scalar {
        safe: Allowed,
        signatures: &[sig!([ArrayInt64] -> String)],
    },
    Collate => "collate" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::Collate),
        collation_propagation: NoArgument,
        suggestible: false,
        signatures: &[sig!([String, String] -> String)],
    },
    Concat => "concat" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(String).concat_coercible(), rep(String).concat_coercible()] -> String),
            sig!([req(Bytes), rep(Bytes)] -> Bytes),
        ],
    },
    ContainsSubstr => "contains_substr" = Scalar {
        constant_expression: Unavailable,
        sql: DREMEL_CALL,
        signatures: &[sig!([
            req(Arbitrary),
            req(String),
            named_opt(String, "json_scope").default(DefaultArgument::String("JSON_VALUES")),
        ] -> Bool)],
    },
    Corr => "corr" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        rejects_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    Cos => "cos" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Cosh => "cosh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    CosineDistance => "cosine_distance" = Scalar { signatures: VECTOR_DISTANCE },
    Cot => "cot" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Coth => "coth" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Count => "count" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Any1] -> Int64)],
    },
    Countif => "countif" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bool] -> Int64)],
    },
    CovarPop => "covar_pop" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        rejects_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    CovarSamp => "covar_samp" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        rejects_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    Csc => "csc" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Csch => "csch" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    CumeDist => "cume_dist" = AnalyticOnly {
        window: Some(ORDERED_WINDOW),
        signatures: &[sig!([] -> Float64)],
    },
    CurrentDate => "current_date" = Scalar {
        column_default: true,
        signatures: &[sig!([opt(String)] -> Date)],
    },
    CurrentDatetime => "current_datetime" = Scalar {
        column_default: true,
        signatures: &[sig!([opt(String)] -> Datetime)],
    },
    CurrentTime => "current_time" = Scalar {
        column_default: true,
        signatures: &[sig!([opt(String)] -> Time)],
    },
    CurrentTimestamp => "current_timestamp" = Scalar {
        column_default: true,
        signatures: &[sig!([] -> Timestamp)],
    },
    Date => "date" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(Timestamp), opt(String)] -> Date),
            sig!([Datetime] -> Date),
            sig!([Int64, Int64, Int64] -> Date),
            sig!([Date] -> Date, NoStringLiterals),
            sig!([String] -> Date, NoStringLiterals),
        ],
    },
    DateAdd => "date_add" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_DATE_FIRST,
    },
    DateBucket => "date_bucket" = Scalar {
        safe: Allowed,
        signatures: &[
            BUCKET_DATE,
            ALIAS_BUCKET_DATETIME,
            ALIAS_BUCKET_TIMESTAMP,
        ],
    },
    DateDiff => "date_diff" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartDiff),
        special_args: Some(SpecialArgumentFamily::DateDiff),
        signatures: &[
            sig!([Date, Date, DatePart] -> Int64),
            sig!([Datetime, Datetime, DatePart] -> Int64, NoLiteralOrParameterStringAt(&[0, 1])),
            sig!([Timestamp, Timestamp, DatePart] -> Int64, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    DateFromUnixDate => "date_from_unix_date" = Scalar {
        safe: Allowed,
        signatures: &[sig!([Int64] -> Date)],
    },
    DateSub => "date_sub" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_DATE_FIRST,
    },
    DateTrunc => "date_trunc" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartTrunc),
        special_args: Some(SpecialArgumentFamily::DateTrunc),
        signatures: &[
            sig!([Date, DatePart] -> Date),
            sig!([Datetime, DatePart] -> Datetime, NoLiteralOrParameterStringAt(&[0, 1])),
            sig!([
                req(Timestamp),
                req(DatePart),
                opt(String),
            ] -> Timestamp, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    Datetime => "datetime" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([Int64, Int64, Int64, Int64, Int64, Int64] -> Datetime),
            sig!([Date, Time] -> Datetime),
            sig!([req(Timestamp), opt(String)] -> Datetime),
            sig!([Date] -> Datetime),
            sig!([Datetime] -> Datetime),
            sig!([String] -> Datetime),
        ],
    },
    DatetimeAdd => "datetime_add" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_DATETIME_FIRST,
    },
    DatetimeBucket => "datetime_bucket" = Scalar {
        safe: Allowed,
        signatures: &[BUCKET_DATETIME, ALIAS_BUCKET_DATE, ALIAS_BUCKET_TIMESTAMP],
    },
    DatetimeDiff => "datetime_diff" = Scalar {
        safe: Allowed,
        post: Some(ArgumentCheck::DatePartDiff),
        special_args: Some(SpecialArgumentFamily::DateDiff),
        signatures: &[
            sig!([Datetime, Datetime, DatePart] -> Int64),
            sig!([Timestamp, Timestamp, DatePart] -> Int64, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    DatetimeSub => "datetime_sub" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_DATETIME_FIRST,
    },
    DatetimeTrunc => "datetime_trunc" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartTrunc),
        special_args: Some(SpecialArgumentFamily::DateTrunc),
        signatures: &[
            sig!([Datetime, DatePart] -> Datetime),
            sig!([
                req(Timestamp),
                req(DatePart),
                opt(String),
            ] -> Timestamp, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    DenseRank => "dense_rank" = AnalyticOnly {
        window: Some(ORDERED_WINDOW),
        signatures: &[sig!([] -> Int64)],
    },
    DestinationNodeId => "destination_node_id" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Deferred),
        suggestible: false,
        signatures: &[sig!([GraphEdge] -> String)],
    },
    DeterministicDecryptBytes => "deterministic_decrypt_bytes" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: DECRYPT_BYTES,
    },
    DeterministicDecryptString => "deterministic_decrypt_string" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: DECRYPT_STRING,
    },
    DeterministicEncrypt => "deterministic_encrypt" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: ENCRYPT,
    },
    Div => "div" = Scalar { safe: Allowed, signatures: DIV_MOD },
    DlpDeterministicDecrypt => "dlp_deterministic_decrypt" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: DLP_CRYPT,
    },
    DlpDeterministicEncrypt => "dlp_deterministic_encrypt" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: DLP_CRYPT,
    },
    DlpKeyChain => "dlp_key_chain" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            req(String).constrained(&NON_NULL_NON_AGGREGATE),
            req(Bytes).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> StructDlpKeyChain)],
    },
    Edges => "edges" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> GraphResult)],
    },
    EditDistance => "edit_distance" = Scalar {
        constant_expression: Rejected,
        signatures: &[
            sig!([req(String), req(String), named_opt(Int64, "max_distance")] -> Int64),
            sig!([req(Bytes), req(Bytes), named_opt(Int64, "max_distance")] -> Int64),
        ],
    },
    ElementDefinitionName => "element_definition_name" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphElement] -> String)],
    },
    ElementId => "element_id" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphElement] -> String)],
    },
    ElementwiseAvg => "elementwise_avg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[
            sig!([ArrayInt64] -> ArrayFloat64),
            sig!([ArrayFloat64] -> ArrayFloat64),
            sig!([ArrayNumeric] -> ArrayNumeric),
            sig!([ArrayBigNumeric] -> ArrayBigNumeric),
            sig!([ArrayInterval] -> ArrayInterval),
        ],
    },
    ElementwiseSum => "elementwise_sum" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[
            sig!([ArrayInt64] -> ArrayInt64),
            sig!([ArrayFloat64] -> ArrayFloat64),
            sig!([ArrayNumeric] -> ArrayNumeric),
            sig!([ArrayBigNumeric] -> ArrayBigNumeric),
            sig!([ArrayInterval] -> ArrayInterval),
        ],
    },
    EndsWith => "ends_with" = Scalar { collation: Operates, signatures: TEXT_PAIR_TO_BOOL },
    Error => "error" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([String] -> Int64)],
    },
    EuclideanDistance => "euclidean_distance" = Scalar { signatures: VECTOR_DISTANCE },
    Exp => "exp" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    FarmFingerprint => "farm_fingerprint" = Scalar {
        signatures: &[sig!([Bytes] -> Int64), sig!([String] -> Int64)],
    },
    First => "first" = Aggregate {
        safe: RejectedByResolver,
        distinct: false,
        match_row_number_order: true,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: &[sig!([Any1] -> Any1)],
    },
    FirstValue => "first_value" = AnalyticOnly {
        window: Some(VALUE_WINDOW),
        signatures: &[sig!([req(Any1).constrained(&NON_NULL)] -> Any1)],
    },
    Flatten => "flatten" = Scalar { script_evaluation: Some(Unsupported) },
    Float64 => "float64" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(Json),
            named_opt(String, "wide_number_mode").default(DefaultArgument::String("round")),
        ] -> Float64)],
    },
    Floor => "floor" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    Format => "format" = Scalar {
        safe: Allowed,
        post: Some(ArgumentCheck::Format),
        collation_propagation: FirstArgument,
        signatures: &[sig!([req(String), rep(Arbitrary)] -> String)],
    },
    FormatDate => "format_date" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([String, Date] -> String),
            sig!([String, Datetime] -> String, NoLiteralOrParameterStringAt(&[1])),
            sig!([
                req(String),
                req(Timestamp),
                opt(String),
            ] -> String, NoLiteralOrParameterStringAt(&[1])),
        ],
    },
    FormatDatetime => "format_datetime" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([String, Datetime] -> String),
            sig!([
                req(String),
                req(Timestamp),
                opt(String),
            ] -> String, NoLiteralOrParameterStringAt(&[1])),
        ],
    },
    FormatTime => "format_time" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String, Time] -> String)],
    },
    FormatTimestamp => "format_timestamp" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(String), req(Timestamp), opt(String)] -> String),
            sig!([String, Datetime] -> String, NoLiteralOrParameterStringAt(&[1])),
        ],
    },
    FpeDecrypt => "fpe_decrypt" = Scalar {
        safe: Allowed,
        script_evaluation: Some(Deferred),
        wraps_array_result: true,
        signatures: FPE,
    },
    FpeEncrypt => "fpe_encrypt" = Scalar {
        safe: Allowed,
        script_evaluation: Some(Deferred),
        wraps_array_result: true,
        signatures: FPE,
    },
    FromBase32 => "from_base32" = Scalar { safe: Allowed, signatures: &[sig!([String] -> Bytes)] },
    FromBase64 => "from_base64" = Scalar { safe: Allowed, signatures: &[sig!([String] -> Bytes)] },
    FromHex => "from_hex" = Scalar { safe: Allowed, signatures: &[sig!([String] -> Bytes)] },
    GenerateArray => "generate_array" = Scalar {
        constant_expression: Rejected,
        signatures: &[
            sig!([req(Int64), req(Int64), opt(Int64)] -> ArrayInt64),
            sig!([req(Numeric), req(Numeric), opt(Numeric)] -> ArrayNumeric, Numeric),
            sig!([
                req(BigNumeric),
                req(BigNumeric),
                opt(BigNumeric),
            ] -> ArrayBigNumeric, BigNumeric),
            sig!([req(Float64), req(Float64), opt(Float64)] -> ArrayFloat64),
        ],
    },
    GenerateDateArray => "generate_date_array" = Scalar {
        constant_expression: Rejected,
        sql: CALL.render(Render::GenerateChronoArray),
        pre: Some(ArgumentCheck::GenerateDateArray),
        special_args: Some(SpecialArgumentFamily::GenerateChronoArray),
        signatures: &[sig!([req(Date), req(Date), opt(Int64), opt(DatePart)] -> ArrayDate)],
    },
    GenerateRangeArray => "generate_range_array" = Scalar {
        constant_expression: Rejected,
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0])),
        signatures: &[
            sig!([req(RangeTimestamp), req(Interval), opt(Bool)] -> ArrayRangeTimestamp),
            sig!([req(RangeDate), req(Interval), opt(Bool)] -> ArrayRangeDate),
            sig!([req(RangeDatetime), req(Interval), opt(Bool)] -> ArrayRangeDatetime),
        ],
    },
    GenerateTimestampArray => "generate_timestamp_array" = Scalar {
        constant_expression: Rejected,
        sql: CALL.render(Render::GenerateChronoArray),
        pre: Some(ArgumentCheck::GenerateTimestampArray),
        special_args: Some(SpecialArgumentFamily::GenerateChronoArray),
        signatures: &[sig!([Timestamp, Timestamp, Int64, DatePart] -> ArrayTimestamp)],
    },
    GenerateUuid => "generate_uuid" = Scalar {
        constant_expression: Rejected,
        column_default: true,
        script_evaluation: Some(Fold),
        volatile: true,
        signatures: &[sig!([] -> String)],
    },
    Greatest => "greatest" = Scalar {
        constant_expression: RejectedWhenCollated,
        pre: Some(ArgumentCheck::GreatestLeast),
        collation: Operates,
        signatures: &[sig!([rep(Any1)] -> Any1)],
    },
    Grouping => "grouping" = Aggregate {
        safe: RejectedByResolver,
        distinct: false,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        post: Some(ArgumentCheck::Grouping("Grouping")),
        signatures: &[sig!([Any1] -> Int64)],
    },
    IeeeDivide => "ieee_divide" = Scalar { signatures: &[sig!([Float64, Float64] -> Float64)] },
    If => "if" = Scalar { signatures: &[sig!([Bool, Any1, Any1] -> Any1)] },
    Ifnull => "ifnull" = Scalar { signatures: &[sig!([Any1, Any1] -> Any1)] },
    Initcap => "initcap" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: &[sig!([req(String), opt(String)] -> String)],
    },
    Instr => "instr" = Scalar {
        safe: Allowed,
        collation: Operates,
        signatures: &[
            sig!([req(String), req(String), opt(Int64), opt(Int64)] -> Int64),
            sig!([req(Bytes), req(Bytes), opt(Int64), opt(Int64)] -> Int64),
        ],
    },
    Int64 => "int64" = Scalar { safe: Allowed, signatures: &[sig!([Json] -> Int64)] },
    IsAcyclic => "is_acyclic" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> Bool)],
    },
    IsFirst => "is_first" = AnalyticOnly {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
        signatures: LITERAL_OR_PARAMETER_INT64_TO_BOOL,
    },
    IsInf => "is_inf" = Scalar { signatures: &[sig!([Float64] -> Bool)] },
    IsLast => "is_last" = AnalyticOnly {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
        signatures: LITERAL_OR_PARAMETER_INT64_TO_BOOL,
    },
    IsNan => "is_nan" = Scalar { signatures: &[sig!([Float64] -> Bool)] },
    IsSimple => "is_simple" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> Bool)],
    },
    IsTrail => "is_trail" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> Bool)],
    },
    JsonArray => "json_array" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: &[sig!([rep(Arbitrary)] -> Json)],
    },
    JsonArrayAppend => "json_array_append" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(Json),
            req(String).constrained(&CONSTANT_EXPRESSION),
            req(Arbitrary),
            rep(String).constrained(&CONSTANT_EXPRESSION),
            rep(Arbitrary),
            named_opt(Bool, "append_each_element").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    JsonArrayInsert => "json_array_insert" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(Json),
            req(String).constrained(&CONSTANT_EXPRESSION),
            req(Arbitrary),
            rep(String).constrained(&CONSTANT_EXPRESSION),
            rep(Arbitrary),
            named_opt(Bool, "insert_each_element").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    JsonExtract => "json_extract" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE,
    },
    JsonExtractArray => "json_extract_array" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE_ARRAY,
    },
    JsonExtractScalar => "json_extract_scalar" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING,
    },
    JsonExtractStringArray => "json_extract_string_array" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING_ARRAY,
    },
    JsonFlatten => "json_flatten" = Scalar {
        safe: Allowed,
        script_evaluation: Some(Deferred),
        suggestible: false,
        signatures: &[sig!([Json] -> ArrayJson)],
    },
    JsonKeys => "json_keys" = Scalar {
        signatures: &[sig!([
            req(Json),
            opt(Int64).default(DefaultArgument::Int64(i64::MAX)),
            named_opt(String, "mode").default(DefaultArgument::String("strict")).constrained(&CONSTANT_EXPRESSION),
        ] -> ArrayString)],
    },
    JsonObject => "json_object" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: &[
            sig!([rep(String), rep(Arbitrary)] -> Json),
            sig!([ArrayString, ArrayAny1] -> Json),
        ],
    },
    JsonQuery => "json_query" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE,
    },
    JsonQueryArray => "json_query_array" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE_ARRAY,
    },
    JsonRemove => "json_remove" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(Json),
            req(String).constrained(&CONSTANT_EXPRESSION),
            rep(String).constrained(&CONSTANT_EXPRESSION),
        ] -> Json)],
    },
    JsonSet => "json_set" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(Json),
            req(String).constrained(&CONSTANT_EXPRESSION),
            req(Arbitrary),
            rep(String).constrained(&CONSTANT_EXPRESSION),
            rep(Arbitrary),
            named_opt(Bool, "create_if_missing").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    JsonStripNulls => "json_strip_nulls" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: &[sig!([
            req(Json),
            opt(String).default(DefaultArgument::String("$")).constrained(&CONSTANT_EXPRESSION),
            named_opt(Bool, "include_arrays").default(DefaultArgument::Bool(true)).constrained(&JSON_STRIP_NULLS_FLAG),
            named_opt(Bool, "remove_empty").default(DefaultArgument::Bool(false)).constrained(&JSON_STRIP_NULLS_FLAG),
        ] -> Json)],
    },
    JsonType => "json_type" = Scalar { signatures: &[sig!([Json] -> String)] },
    JsonValue => "json_value" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING,
    },
    JsonValueArray => "json_value_array" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING_ARRAY,
    },
    JustifyDays => "justify_days" = Scalar { signatures: &[sig!([Interval] -> Interval)] },
    JustifyHours => "justify_hours" = Scalar { signatures: &[sig!([Interval] -> Interval)] },
    JustifyInterval => "justify_interval" = Scalar { signatures: &[sig!([Interval] -> Interval)] },
    Labels => "labels" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphElement] -> ArrayString)],
    },
    Lag => "lag" = AnalyticOnly { window: Some(ORDERED_WINDOW), signatures: OFFSET_WITH_DEFAULT },
    Last => "last" = Aggregate {
        safe: RejectedByResolver,
        distinct: false,
        match_row_number_order: true,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: &[sig!([Any1] -> Any1)],
    },
    LastDay => "last_day" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartLastDay),
        special_args: Some(SpecialArgumentFamily::DateTrunc),
        signatures: &[
            sig!([req(Date), opt(DatePart)] -> Date),
            sig!([req(Datetime), opt(DatePart)] -> Date),
        ],
    },
    LastValue => "last_value" = AnalyticOnly {
        window: Some(VALUE_WINDOW),
        signatures: &[sig!([req(Any1).constrained(&NON_NULL)] -> Any1)],
    },
    LaxBool => "lax_bool" = Scalar { suggestible: false, signatures: &[sig!([Json] -> Bool)] },
    LaxFloat64 => "lax_float64" = Scalar { signatures: &[sig!([Json] -> Float64)] },
    LaxInt64 => "lax_int64" = Scalar { suggestible: false, signatures: &[sig!([Json] -> Int64)] },
    LaxString => "lax_string" = Scalar {
        suggestible: false,
        signatures: &[sig!([Json] -> String)],
    },
    Lead => "lead" = AnalyticOnly { window: Some(ORDERED_WINDOW), signatures: OFFSET_WITH_DEFAULT },
    Least => "least" = Scalar {
        constant_expression: RejectedWhenCollated,
        pre: Some(ArgumentCheck::GreatestLeast),
        collation: Operates,
        signatures: &[sig!([rep(Any1)] -> Any1)],
    },
    Left => "left" = Scalar { safe: Allowed, signatures: VALUE_AND_COUNT },
    Length => "length" = Scalar { signatures: TEXT_TO_INT64 },
    Ln => "ln" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    Log => "log" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(Float64), opt(Float64)] -> Float64),
            sig!([req(Numeric), opt(Numeric)] -> Numeric, Numeric),
            sig!([req(BigNumeric), opt(BigNumeric)] -> BigNumeric, BigNumeric),
        ],
    },
    Log10 => "log10" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    LogicalAnd => "logical_and" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bool] -> Bool)],
    },
    LogicalOr => "logical_or" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bool] -> Bool)],
    },
    Lower => "lower" = Scalar { signatures: TEXT_TO_SAME_TYPE },
    Lpad => "lpad" = Scalar { constant_expression: Rejected, safe: Allowed, signatures: PAD },
    Ltrim => "ltrim" = Scalar { safe: Allowed, signatures: TRIM_LIKE },
    MakeInterval => "make_interval" = Scalar {
        signatures: &[sig!([
            pos_or_named(Int64, "year").default(DefaultArgument::Int64(0)),
            pos_or_named(Int64, "month").default(DefaultArgument::Int64(0)),
            pos_or_named(Int64, "day").default(DefaultArgument::Int64(0)),
            pos_or_named(Int64, "hour").default(DefaultArgument::Int64(0)),
            pos_or_named(Int64, "minute").default(DefaultArgument::Int64(0)),
            pos_or_named(Int64, "second").default(DefaultArgument::Int64(0)),
        ] -> Interval)],
    },
    MatchNumber => "match_number" = Scalar { script_evaluation: Some(Unsupported) },
    MatchRowNumber => "match_row_number" = Scalar { script_evaluation: Some(Unsupported) },
    Max => "max" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        pre: Some(ArgumentCheck::Ordering("MAX")),
        collation: Operates,
        signatures: &[sig!([Any1] -> Any1)],
    },
    MaxBy => "max_by" = Aggregate {
        sql: BIGQUERY_CALL,
        distinct: false,
        having_modifier: false,
        signatures: BY_EXTREME,
    },
    Md5 => "md5" = Scalar { signatures: DIGEST },
    Min => "min" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        pre: Some(ArgumentCheck::Ordering("MIN")),
        collation: Operates,
        signatures: &[sig!([Any1] -> Any1)],
    },
    MinBy => "min_by" = Aggregate {
        sql: BIGQUERY_CALL,
        distinct: false,
        having_modifier: false,
        signatures: BY_EXTREME,
    },
    Mod => "mod" = Scalar { safe: Allowed, signatures: DIV_MOD },
    Next => "next" = Scalar { script_evaluation: Some(Unsupported) },
    Nodes => "nodes" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> GraphResult)],
    },
    Normalize => "normalize" = Scalar {
        special_args: Some(SpecialArgumentFamily::StringNormalize),
        signatures: &[sig!([req(String), opt(NormalizeMode)] -> String)],
    },
    NormalizeAndCasefold => "normalize_and_casefold" = Scalar {
        special_args: Some(SpecialArgumentFamily::StringNormalize),
        signatures: &[sig!([req(String), opt(NormalizeMode)] -> String)],
    },
    NthValue => "nth_value" = AnalyticOnly {
        window: Some(VALUE_WINDOW),
        signatures: &[sig!([req(Any1), req(Int64).constrained(&NOT_AGGREGATE_POSITIVE)] -> Any1)],
    },
    Ntile => "ntile" = AnalyticOnly {
        window: Some(ORDERED_WINDOW),
        signatures: &[sig!([req(Int64).constrained(&NOT_AGGREGATE_POSITIVE)] -> Int64)],
    },
    Nullif => "nullif" = Scalar {
        constant_expression: RejectedWhenCollated,
        post: Some(ArgumentCheck::Equality("NULLIF")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Any1)],
    },
    ParseBignumeric => "parse_bignumeric" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String] -> BigNumeric)],
    },
    ParseDate => "parse_date" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String, String] -> Date)],
    },
    ParseDatetime => "parse_datetime" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String, String] -> Datetime)],
    },
    ParseJson => "parse_json" = Scalar {
        safe: Allowed,
        signatures: &[sig!([
            req(String),
            named_opt(String, "wide_number_mode").default(DefaultArgument::String("exact")),
        ] -> Json)],
    },
    ParseNumeric => "parse_numeric" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String] -> Numeric)],
    },
    ParseTime => "parse_time" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String, String] -> Time)],
    },
    ParseTimestamp => "parse_timestamp" = Scalar {
        safe: Allowed,
        signatures: &[sig!([req(String), req(String), opt(String)] -> Timestamp)],
    },
    Path => "path" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([req(GraphNode), rep(GraphEdge), rep(GraphNode)] -> GraphResult)],
    },
    PathFirst => "path_first" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> GraphResult)],
    },
    PathLast => "path_last" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> GraphResult)],
    },
    PathLength => "path_length" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphPath] -> Int64)],
    },
    PercentRank => "percent_rank" = AnalyticOnly {
        window: Some(ORDERED_WINDOW),
        signatures: &[sig!([] -> Float64)],
    },
    PercentileCont => "percentile_cont" = AggregateOverOnly {
        window: Some(WindowSupport { null_handling: true, ..UNORDERED_WINDOW }),
        distinct: false,
        signatures: &[
            sig!([req(Float64), req(Float64).constrained(&PERCENTILE)] -> Float64),
            sig!([
                req(Numeric),
                req(Numeric).constrained(&PERCENTILE),
            ] -> Numeric, AllArgumentsNumericOrBigNumeric),
            sig!([
                req(BigNumeric),
                req(BigNumeric).constrained(&PERCENTILE),
            ] -> BigNumeric, AllArgumentsNumericOrBigNumeric),
        ],
    },
    PercentileDisc => "percentile_disc" = AggregateOverOnly {
        window: Some(WindowSupport { null_handling: true, ..UNORDERED_WINDOW }),
        distinct: false,
        collation: Operates,
        signatures: &[
            sig!([
                req(Any1).constrained(&COMPARABLE),
                req(Float64).constrained(&PERCENTILE),
            ] -> Any1),
            sig!([
                req(Any1).constrained(&COMPARABLE),
                req(Numeric).constrained(&PERCENTILE),
            ] -> Any1, LastArgumentNumericOrBigNumeric),
            sig!([
                req(Any1).constrained(&COMPARABLE),
                req(BigNumeric).constrained(&PERCENTILE),
            ] -> Any1, LastArgumentNumericOrBigNumeric),
        ],
    },
    Pow => "pow" | "power" = Scalar { safe: Allowed, signatures: DECIMAL_BINARY },
    Prev => "prev" = Scalar { script_evaluation: Some(Unsupported) },
    PropertyExists => "property_exists" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
    },
    PropertyNames => "property_names" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphElement] -> ArrayString)],
    },
    Rand => "rand" = Scalar {
        constant_expression: Rejected,
        column_default: true,
        script_evaluation: Some(Fold),
        volatile: true,
        signatures: &[sig!([] -> Float64)],
    },
    Range => "range" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::RangeConstructor),
        signatures: &[
            sig!([Date, Date] -> RangeDate),
            sig!([Datetime, Datetime] -> RangeDatetime),
            sig!([Timestamp, Timestamp] -> RangeTimestamp),
        ],
    },
    RangeBucket => "range_bucket" = Scalar {
        constant_expression: RejectedWhenCollated,
        safe: Allowed,
        pre: Some(ArgumentCheck::RangeBucket),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: &[sig!([Any1, ArrayAny1] -> Int64)],
    },
    RangeContains => "range_contains" = Scalar {
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0])),
        signatures: &[sig!([RangeAny1, RangeAny1] -> Bool), sig!([RangeAny1, Any1] -> Bool)],
    },
    RangeEnd => "range_end" = Scalar {
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0])),
        signatures: &[sig!([RangeAny1] -> Any1)],
    },
    RangeIntersect => "range_intersect" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0])),
        signatures: &[sig!([RangeAny1, RangeAny1] -> RangeAny1)],
    },
    RangeOverlaps => "range_overlaps" = Scalar {
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0, 1])),
        signatures: &[sig!([RangeAny1, RangeAny1] -> Bool)],
    },
    RangeStart => "range_start" = Scalar {
        pre: Some(ArgumentCheck::RangeArgumentsMustBeTyped(&[0])),
        signatures: &[sig!([RangeAny1] -> Any1)],
    },
    Rank => "rank" = AnalyticOnly {
        window: Some(ORDERED_WINDOW),
        signatures: &[sig!([] -> Int64)],
    },
    RegexpContains => "regexp_contains" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    RegexpExtract => "regexp_extract" | "regexp_substr" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: &[
            sig!([req(String), req(String), opt(Int64), opt(Int64)] -> String),
            sig!([req(Bytes), req(Bytes), opt(Int64), opt(Int64)] -> Bytes),
        ],
    },
    RegexpExtractAll => "regexp_extract_all" = Scalar {
        collation: Rejects,
        signatures: &[sig!([String, String] -> ArrayString), sig!([Bytes, Bytes] -> ArrayBytes)],
    },
    RegexpInstr => "regexp_instr" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: &[
            sig!([req(String), req(String), opt(Int64), opt(Int64), opt(Int64)] -> Int64),
            sig!([req(Bytes), req(Bytes), opt(Int64), opt(Int64), opt(Int64)] -> Int64),
        ],
    },
    RegexpReplace => "regexp_replace" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        collation: Rejects,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Repeat => "repeat" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: VALUE_AND_COUNT,
    },
    Replace => "replace" = Scalar {
        safe: Allowed,
        collation: Operates,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Reverse => "reverse" = Scalar { signatures: TEXT_TO_SAME_TYPE },
    Right => "right" = Scalar { safe: Allowed, signatures: VALUE_AND_COUNT },
    Round => "round" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Float64, Int64] -> Float64),
            sig!([Numeric, Int64] -> Numeric, Numeric),
            sig!([BigNumeric, Int64] -> BigNumeric, BigNumeric),
            sig!([Numeric, Int64, RoundingMode] -> Numeric, Numeric),
            sig!([BigNumeric, Int64, RoundingMode] -> BigNumeric, BigNumeric),
        ],
    },
    RowNumber => "row_number" = AnalyticOnly {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
        signatures: &[sig!([] -> Int64)],
    },
    Rpad => "rpad" = Scalar { constant_expression: Rejected, safe: Allowed, signatures: PAD },
    Rtrim => "rtrim" = Scalar { safe: Allowed, signatures: TRIM_LIKE },
    S2Cellidfrompoint => "s2_cellidfrompoint" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([
            req(Geography),
            pos_or_named(Int64, "level").default(DefaultArgument::Int64(30)),
        ] -> Int64)],
    },
    S2Coveringcellids => "s2_coveringcellids" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([
            req(Geography),
            named_opt(Int64, "min_level").default(DefaultArgument::Int64(0)),
            named_opt(Int64, "max_level").default(DefaultArgument::Int64(30)),
            named_opt(Int64, "max_cells").default(DefaultArgument::Int64(8)),
            named_opt(Float64, "buffer").default(DefaultArgument::Float64(0.0)),
        ] -> ArrayInt64)],
    },
    SafeAdd => "safe_add" = Scalar { signatures: ARITHMETIC_BINARY },
    SafeConvertBytesToString => "safe_convert_bytes_to_string" = Scalar {
        signatures: &[sig!([Bytes] -> String)],
    },
    SafeDivide => "safe_divide" = Scalar { signatures: DECIMAL_BINARY },
    SafeMultiply => "safe_multiply" = Scalar { signatures: ARITHMETIC_BINARY },
    SafeNegate => "safe_negate" = Scalar {
        coercible: false,
        signatures: &[
            sig!([Int64] -> Int64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
        ],
    },
    SafeSubtract => "safe_subtract" = Scalar {
        signatures: &[
            sig!([Int64, Int64] -> Int64),
            sig!([Numeric, Numeric] -> Numeric, Numeric),
            sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Float64, Float64] -> Float64, FloatingPoint),
        ],
    },
    Same => "same" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        pre: Some(ArgumentCheck::MinimumArguments(2)),
        suggestible: false,
        signatures: &[sig!([rep(GraphElement)] -> Bool)],
    },
    Search => "search" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            req(Arbitrary),
            req(String).constrained(&CONSTANT_EXPRESSION),
            named_opt(String, "json_scope"),
            named_opt(String, "analyzer"),
            named_opt(String, "analyzer_options"),
        ] -> Bool)],
    },
    Sec => "sec" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Sech => "sech" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    SessionUser => "session_user" = Scalar {
        constant_expression: Rejected,
        column_default: true,
        signatures: &[sig!([] -> String)],
    },
    Sha1 => "sha1" = Scalar { signatures: DIGEST },
    Sha256 => "sha256" = Scalar { signatures: DIGEST },
    Sha512 => "sha512" = Scalar { signatures: DIGEST },
    Sign => "sign" = Scalar {
        signatures: &[
            sig!([Int64] -> Int64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
        ],
    },
    Sin => "sin" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Sinh => "sinh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Soundex => "soundex" = Scalar { safe: Allowed, signatures: &[sig!([String] -> String)] },
    SourceNodeId => "source_node_id" = Scalar {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        suggestible: false,
        signatures: &[sig!([GraphEdge] -> String)],
    },
    Split => "split" = Scalar {
        collation: Operates,
        wraps_array_result: true,
        signatures: &[
            sig!([req(String), opt(String)] -> ArrayString),
            sig!([Bytes, Bytes] -> ArrayBytes),
        ],
    },
    Sqrt => "sqrt" = Scalar { safe: Allowed, signatures: DECIMAL_UNARY },
    StartsWith => "starts_with" = Scalar { collation: Operates, signatures: TEXT_PAIR_TO_BOOL },
    StddevPop => "stddev_pop" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: UNARY_STATISTIC,
    },
    StAngle => "st_angle" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Geography, Geography] -> Float64)],
    },
    StArea => "st_area" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Bool)] -> Float64)],
    },
    StAsbinary => "st_asbinary" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Bytes)],
    },
    StAsgeojson => "st_asgeojson" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Int64)] -> String)],
    },
    StAstext => "st_astext" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> String)],
    },
    StAzimuth => "st_azimuth" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Geography] -> Float64)],
    },
    StBoundary => "st_boundary" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StBoundingbox => "st_boundingbox" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> GeographyBoundingBox)],
    },
    StBuffer => "st_buffer" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([
            req(Geography),
            req(Float64),
            pos_or_named(Float64, "num_seg_quarter_circle").default(DefaultArgument::Float64(8.0)),
            pos_or_named(Bool, "use_spheroid").default(DefaultArgument::Bool(false)),
            named_opt(String, "endcap").default(DefaultArgument::String("ROUND")),
            named_opt(String, "side").default(DefaultArgument::String("BOTH")),
        ] -> Geography)],
    },
    StBufferwithtolerance => "st_bufferwithtolerance" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([
            req(Geography),
            req(Float64),
            pos_or_named(Float64, "tolerance_meters").required(),
            pos_or_named(Bool, "use_spheroid").default(DefaultArgument::Bool(false)),
            named_opt(String, "endcap").default(DefaultArgument::String("ROUND")),
            named_opt(String, "side").default(DefaultArgument::String("BOTH")),
        ] -> Geography)],
    },
    StCentroid => "st_centroid" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StCentroidAgg => "st_centroid_agg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Geography] -> Geography)],
    },
    StClosestpoint => "st_closestpoint" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), req(Geography), opt(Bool)] -> Geography)],
    },
    StClusterdbscan => "st_clusterdbscan" = AnalyticOnly {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
        signatures: &[sig!([
            req(Geography),
            req(Float64).constrained(&NOT_AGGREGATE_NON_NEGATIVE),
            req(Int64).constrained(&NOT_AGGREGATE_NON_NEGATIVE),
        ] -> Int64)],
    },
    StContains => "st_contains" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StConvexhull => "st_convexhull" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StCoveredby => "st_coveredby" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StCovers => "st_covers" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StDifference => "st_difference" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Geography] -> Geography)],
    },
    StDimension => "st_dimension" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Int64)],
    },
    StDisjoint => "st_disjoint" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StDistance => "st_distance" = Scalar {
        constant_expression: Rejected,
        signatures: GEOGRAPHY_PAIR_MEASURE,
    },
    StDump => "st_dump" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Int64)] -> ArrayGeography)],
    },
    StDwithin => "st_dwithin" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([req(Geography), req(Geography), req(Float64), opt(Bool)] -> Bool)],
    },
    StEndpoint => "st_endpoint" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StEquals => "st_equals" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StExtent => "st_extent" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Geography] -> GeographyBoundingBox)],
    },
    StExteriorring => "st_exteriorring" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StGeogfrom => "st_geogfrom" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Bytes] -> Geography), sig!([String] -> Geography)],
    },
    StGeogfromgeojson => "st_geogfromgeojson" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[
            sig!([String] -> Geography),
            sig!([
                req(String),
                named_opt(Bool, "make_valid").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
            ] -> Geography),
        ],
    },
    StGeogfromtext => "st_geogfromtext" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[
            sig!([req(String), opt(Bool).constrained(&LITERAL_OR_PARAMETER)] -> Geography),
            sig!([
                req(String),
                named_opt(Bool, "oriented").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "planar").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "make_valid").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
            ] -> Geography),
        ],
    },
    StGeogfromwkb => "st_geogfromwkb" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[
            sig!([Bytes] -> Geography),
            sig!([String] -> Geography),
            sig!([
                req(Bytes),
                named_opt(Bool, "oriented").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "planar").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "make_valid").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
            ] -> Geography),
            sig!([
                req(String),
                named_opt(Bool, "oriented").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "planar").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
                named_opt(Bool, "make_valid").default(DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
            ] -> Geography),
        ],
    },
    StGeogpoint => "st_geogpoint" = Scalar {
        constant_expression: Rejected,
        column_default: true,
        safe: Allowed,
        signatures: &[sig!([Float64, Float64] -> Geography)],
    },
    StGeogpointfromgeohash => "st_geogpointfromgeohash" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([String] -> Geography)],
    },
    StGeohash => "st_geohash" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Int64)] -> String)],
    },
    StGeometrytype => "st_geometrytype" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> String)],
    },
    StHausdorffdistance => "st_hausdorffdistance" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([
            req(Geography),
            req(Geography),
            named_opt(Bool, "directed").default(DefaultArgument::Bool(false)),
        ] -> Float64)],
    },
    StHausdorffdwithin => "st_hausdorffdwithin" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([
            req(Geography),
            req(Geography),
            req(Float64),
            named_opt(Bool, "directed").default(DefaultArgument::Bool(false)),
        ] -> Bool)],
    },
    StInteriorrings => "st_interiorrings" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> ArrayGeography)],
    },
    StIntersection => "st_intersection" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Geography] -> Geography)],
    },
    StIntersects => "st_intersects" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StIntersectsbox => "st_intersectsbox" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Float64, Float64, Float64, Float64] -> Bool)],
    },
    StIsclosed => "st_isclosed" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Bool)],
    },
    StIscollection => "st_iscollection" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Bool)],
    },
    StIsempty => "st_isempty" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Bool)],
    },
    StIsring => "st_isring" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Bool)],
    },
    StLength => "st_length" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Bool)] -> Float64)],
    },
    StLineinterpolatepoint => "st_lineinterpolatepoint" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Float64] -> Geography)],
    },
    StLinelocatepoint => "st_linelocatepoint" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Geography] -> Float64)],
    },
    StLinesubstring => "st_linesubstring" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Float64, Float64] -> Geography)],
    },
    StMakeline => "st_makeline" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY,
    },
    StMakepolygon => "st_makepolygon" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([req(Geography), opt(ArrayGeography)] -> Geography)],
    },
    StMakepolygonoriented => "st_makepolygonoriented" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([ArrayGeography] -> Geography)],
    },
    StMaxdistance => "st_maxdistance" = Scalar {
        constant_expression: Rejected,
        signatures: GEOGRAPHY_PAIR_MEASURE,
    },
    StNearestNeighbors => "st_nearest_neighbors" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Any1, Geography, Geography, Int64] -> NearestNeighborsStruct)],
    },
    StNpoints => "st_npoints" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Int64)],
    },
    StNumgeometries => "st_numgeometries" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Int64)],
    },
    StNumpoints => "st_numpoints" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography] -> Int64)],
    },
    StPerimeter => "st_perimeter" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([req(Geography), opt(Bool)] -> Float64)],
    },
    StPointn => "st_pointn" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Int64] -> Geography)],
    },
    StRegionstats => "st_regionstats" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            req(Geography),
            req(String),
            pos_or_named(String, "band"),
            named_opt(String, "include"),
            named_opt(Json, "options"),
        ] -> GeographyRegionStats)],
    },
    StSimplify => "st_simplify" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Float64] -> Geography)],
    },
    StSnaptogrid => "st_snaptogrid" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([Geography, Float64] -> Geography)],
    },
    StStartpoint => "st_startpoint" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> Geography)],
    },
    StTouches => "st_touches" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StUnion => "st_union" = Scalar {
        constant_expression: Rejected,
        signatures: GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY,
    },
    StUnionAgg => "st_union_agg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Geography] -> Geography)],
    },
    StWithin => "st_within" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography, Geography] -> Bool)],
    },
    StX => "st_x" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> Float64)],
    },
    StY => "st_y" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Geography] -> Float64)],
    },
    StddevSamp => "stddev_samp" | "stddev" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: UNARY_STATISTIC,
    },
    String => "string" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(Timestamp), opt(String)] -> String),
            sig!([Date] -> String),
            sig!([Time] -> String),
            sig!([Datetime] -> String),
            sig!([Json] -> String),
        ],
    },
    StringAgg => "string_agg" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        order_by_arguments: true,
        signatures: &[
            sig!([String] -> String),
            sig!([req(String), req(String).constrained(&NON_NULL_NON_AGGREGATE)] -> String),
            sig!([Bytes] -> Bytes),
            sig!([req(Bytes), req(Bytes).constrained(&NON_NULL_NON_AGGREGATE)] -> Bytes),
        ],
    },
    Strpos => "strpos" = Scalar {
        collation: Operates,
        signatures: &[sig!([String, String] -> Int64), sig!([Bytes, Bytes] -> Int64)],
    },
    Substr => "substr" | "substring" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(String), req(Int64), opt(Int64)] -> String),
            sig!([req(Bytes), req(Int64), opt(Int64)] -> Bytes),
        ],
    },
    Sum => "sum" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[
            sig!([Int64] -> Int64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Interval] -> Interval),
        ],
    },
    Tan => "tan" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    Tanh => "tanh" = Scalar { safe: Allowed, signatures: &[sig!([Float64] -> Float64)] },
    TextAnalyze => "text_analyze" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        wraps_array_result: true,
        signatures: &[sig!([
            req(String),
            named_opt(String, "analyzer"),
            named_opt(String, "analyzer_options"),
        ] -> ArrayString)],
    },
    TfIdf => "tf_idf" = AnalyticOnly {
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        wraps_array_result: true,
        signatures: &[sig!([
            req(ArrayString),
            opt(Int64).constrained(&TF_IDF_VOCABULARY_SIZE),
            opt(Int64).constrained(&NOT_AGGREGATE_NON_NEGATIVE),
        ] -> ArrayIndexValue)],
    },
    Time => "time" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([Int64, Int64, Int64] -> Time),
            sig!([req(Timestamp), opt(String)] -> Time),
            sig!([Datetime] -> Time),
            sig!([Time] -> Time),
        ],
    },
    TimeAdd => "time_add" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartTimeAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: &[sig!([Time, Int64, DatePart] -> Time)],
    },
    TimeDiff => "time_diff" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartDiff),
        special_args: Some(SpecialArgumentFamily::DateDiff),
        signatures: &[sig!([Time, Time, DatePart] -> Int64)],
    },
    TimeSub => "time_sub" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartTimeAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: &[sig!([Time, Int64, DatePart] -> Time)],
    },
    TimeTrunc => "time_trunc" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartTrunc),
        special_args: Some(SpecialArgumentFamily::DateTrunc),
        signatures: &[sig!([Time, DatePart] -> Time)],
    },
    Timestamp => "timestamp" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([req(String), opt(String)] -> Timestamp),
            sig!([req(Date), opt(String)] -> Timestamp),
            sig!([req(Datetime), opt(String)] -> Timestamp),
            sig!([Timestamp] -> Timestamp),
        ],
    },
    TimestampAdd => "timestamp_add" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_TIMESTAMP_FIRST,
    },
    TimestampBucket => "timestamp_bucket" = Scalar {
        safe: Allowed,
        signatures: &[
            BUCKET_TIMESTAMP,
            ALIAS_BUCKET_DATETIME,
            ALIAS_BUCKET_DATE,
        ],
    },
    TimestampDiff => "timestamp_diff" = Scalar {
        safe: Allowed,
        post: Some(ArgumentCheck::DatePartDiff),
        special_args: Some(SpecialArgumentFamily::DateDiff),
        signatures: &[
            sig!([Timestamp, Timestamp, DatePart] -> Int64),
            sig!([Datetime, Datetime, DatePart] -> Int64, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    TimestampFromUnixMicros => "timestamp_from_unix_micros" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampFromUnixMillis => "timestamp_from_unix_millis" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampFromUnixSeconds => "timestamp_from_unix_seconds" = Scalar {
        safe: Allowed,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampMicros => "timestamp_micros" = Scalar {
        safe: Allowed,
        signatures: &[sig!([Int64] -> Timestamp)],
    },
    TimestampMillis => "timestamp_millis" = Scalar {
        safe: Allowed,
        signatures: &[sig!([Int64] -> Timestamp)],
    },
    TimestampSeconds => "timestamp_seconds" = Scalar {
        safe: Allowed,
        signatures: &[sig!([Int64] -> Timestamp)],
    },
    TimestampSub => "timestamp_sub" = Scalar {
        safe: Allowed,
        sql: CALL.render(Render::DateAddOrSub),
        pre: Some(ArgumentCheck::DatePartAddSub),
        special_args: Some(SpecialArgumentFamily::DateAdd),
        signatures: TEMPORAL_SHIFT_TIMESTAMP_FIRST,
    },
    TimestampTrunc => "timestamp_trunc" = Scalar {
        safe: Allowed,
        pre: Some(ArgumentCheck::DatePartTrunc),
        special_args: Some(SpecialArgumentFamily::DateTrunc),
        signatures: &[
            sig!([req(Timestamp), req(DatePart), opt(String)] -> Timestamp),
            sig!([Datetime, DatePart] -> Datetime, NoLiteralOrParameterStringAt(&[0, 1])),
        ],
    },
    ToBase32 => "to_base32" = Scalar { signatures: &[sig!([Bytes] -> String)] },
    ToBase64 => "to_base64" = Scalar { signatures: &[sig!([Bytes] -> String)] },
    ToCodePoints => "to_code_points" = Scalar {
        safe: Allowed,
        signatures: &[sig!([String] -> ArrayInt64), sig!([Bytes] -> ArrayInt64)],
    },
    ToHex => "to_hex" = Scalar { signatures: &[sig!([Bytes] -> String)] },
    ToJson => "to_json" = Scalar {
        signatures: &[sig!([
            req(Any1),
            named_opt(Bool, "stringify_wide_numbers").default(DefaultArgument::Bool(false)),
        ] -> Json)],
    },
    ToJsonString => "to_json_string" = Scalar {
        collation_propagation: NoArgument,
        signatures: &[sig!([req(Any1), opt(Bool)] -> String)],
    },
    Translate => "translate" = Scalar {
        safe: Allowed,
        collation: Rejects,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Trim => "trim" = Scalar { safe: Allowed, signatures: TRIM_LIKE },
    Trunc => "trunc" = Scalar {
        safe: Allowed,
        signatures: &[
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Float64, Int64] -> Float64),
            sig!([Numeric, Int64] -> Numeric, Numeric),
            sig!([BigNumeric, Int64] -> BigNumeric, BigNumeric),
        ],
    },
    Typeof => "typeof" = Scalar {
        safe: Allowed,
        collation_propagation: NoArgument,
        signatures: &[sig!([Arbitrary] -> String)],
    },
    Unicode => "unicode" = Scalar { safe: Allowed, signatures: &[sig!([String] -> Int64)] },
    UnixDate => "unix_date" = Scalar { signatures: &[sig!([Date] -> Int64)] },
    UnixMicros => "unix_micros" = Scalar { signatures: &[sig!([Timestamp] -> Int64)] },
    UnixMillis => "unix_millis" = Scalar { signatures: &[sig!([Timestamp] -> Int64)] },
    UnixSeconds => "unix_seconds" = Scalar { signatures: &[sig!([Timestamp] -> Int64)] },
    Upper => "upper" = Scalar { signatures: TEXT_TO_SAME_TYPE },
    VarPop => "var_pop" = Aggregate { window: Some(AGGREGATE_WINDOW), signatures: UNARY_STATISTIC },
    VarSamp => "var_samp" | "variance" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: UNARY_STATISTIC,
    },
    ZstdCompress => "zstd_compress" = Scalar {
        script_evaluation: Some(Deferred),
        signatures: &[
            sig!([
                req(Bytes),
                pos_or_named(Int64, "level").default(DefaultArgument::Int64(3)),
            ] -> Bytes),
            sig!([
                req(String),
                pos_or_named(Int64, "level").default(DefaultArgument::Int64(3)),
            ] -> Bytes),
        ],
    },
    ZstdDecompressToBytes => "zstd_decompress_to_bytes" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([
            req(Bytes),
            named_opt(Int64, "size_limit").default(DefaultArgument::Int64(1 << 30)),
        ] -> Bytes)],
    },
    ZstdDecompressToString => "zstd_decompress_to_string" = Scalar {
        constant_expression: Rejected,
        signatures: &[sig!([
            req(Bytes),
            named_opt(Int64, "size_limit").default(DefaultArgument::Int64(1 << 30)),
        ] -> String)],
    },
    AeadDecryptBytes => "aead.decrypt_bytes" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: DECRYPT_BYTES,
    },
    AeadDecryptString => "aead.decrypt_string" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: DECRYPT_STRING,
    },
    AeadEncrypt => "aead.encrypt" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        volatile: true,
        signatures: ENCRYPT,
    },
    AeadEnvelopeDecryptBytes => "aead.envelope_decrypt_bytes" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([String, Bytes, Bytes, Bytes] -> Bytes)],
    },
    AeadEnvelopeDecryptString => "aead.envelope_decrypt_string" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([String, Bytes, Bytes, String] -> String)],
    },
    AeadEnvelopeEncrypt => "aead.envelope_encrypt" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        volatile: true,
        signatures: &[
            sig!([String, Bytes, String, String] -> Bytes),
            sig!([String, Bytes, Bytes, Bytes] -> Bytes),
        ],
    },
    AiAgg => "ai.agg" = Aggregate {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([
                req(Any1),
                req(Any2),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
            sig!([
                req(Any1),
                req(Any2),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "output_schema").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
        ],
    },
    AiClassify => "ai.classify" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([
                pos_or_named(Any1, "input").required(),
                pos_or_named(Any2, "categories").required(),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
                named_opt(ArrayAny4, "embeddings"),
                named_opt(ArrayAny3, "examples"),
                named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "optimization_mode").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
            sig!([
                pos_or_named(Any1, "input").required(),
                pos_or_named(Any2, "categories").required(),
                named_opt(String, "output_mode").required(),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
                named_opt(ArrayAny4, "embeddings"),
                named_opt(ArrayAny3, "examples"),
                named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "optimization_mode").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
        ],
    },
    AiCountTokens => "ai.count_tokens" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            req(String),
            named_opt(String, "endpoint"),
            named_opt(String, "title"),
            named_opt(String, "model"),
        ] -> ComputedResult)],
    },
    AiEmbed => "ai.embed" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([
                pos_or_named(String, "content").required(),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "task_type").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "title"),
                named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
            sig!([
                pos_or_named(Any1, "content").required(),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
            sig!([
                pos_or_named(String, "content").required(),
                named_opt(String, "model").required(),
                named_opt(String, "task_type").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
        ],
    },
    AiGenerate => "ai.generate" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            pos_or_named(Arbitrary, "prompt").required(),
            named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
            named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "output_schema").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "request_type").constrained(&LITERAL_OR_PARAMETER),
        ] -> ComputedResult)],
    },
    AiGenerateBool => "ai.generate_bool" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: AI_GENERATE_SCALAR,
    },
    AiGenerateDouble => "ai.generate_double" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: AI_GENERATE_SCALAR,
    },
    AiGenerateInt => "ai.generate_int" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: AI_GENERATE_SCALAR,
    },
    AiIf => "ai.if" = Scalar {
        constant_expression: Rejected,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            pos_or_named(Any1, "prompt").required(),
            named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
            named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            named_opt(ArrayAny2, "embeddings"),
            named_opt(ArrayAny3, "examples"),
            named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "optimization_mode").constrained(&LITERAL_OR_PARAMETER),
        ] -> ComputedResult)],
    },
    AiScore => "ai.score" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            pos_or_named(Any1, "prompt").required(),
            named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
            named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            named_opt(Float64, "max_error_ratio").constrained(&LITERAL_OR_PARAMETER),
        ] -> ComputedResult)],
    },
    AiSimilarity => "ai.similarity" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([
                pos_or_named(Any1, "content1").required(),
                pos_or_named(Any2, "content2").required(),
                named_opt(String, "connection_id").constrained(&LITERAL_OR_PARAMETER),
                named_opt(String, "endpoint").constrained(&LITERAL_OR_PARAMETER),
                named_opt(Json, "model_params").constrained(&LITERAL_OR_PARAMETER),
            ] -> ComputedResult),
            sig!([
                pos_or_named(String, "content1").required(),
                pos_or_named(String, "content2").required(),
                named_opt(String, "model").required(),
            ] -> ComputedResult),
        ],
    },
    AiTranslate => "ai.translate" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            pos_or_named(String, "content").required(),
            pos_or_named(String, "target_language").required(),
            named_opt(String, "source_language"),
            named_opt(String, "model").constrained(&ANALYSIS_TIME_CONSTANT),
            named_opt(Bool, "return_details").constrained(&ANALYSIS_TIME_CONSTANT),
            named_opt(Json, "options").constrained(&ANALYSIS_TIME_CONSTANT),
        ] -> ComputedResult)],
    },
    HllCountExtract => "hll_count.extract" = Scalar {
        safe: Allowed,
        signatures: &[sig!([Bytes] -> Int64)],
    },
    HllCountInit => "hll_count.init" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        collation: Operates,
        signatures: &[
            sig!([req(Int64), opt(Int64).constrained(&HLL_PRECISION)] -> Bytes),
            sig!([req(Numeric), opt(Int64).constrained(&HLL_PRECISION)] -> Bytes, Numeric),
            sig!([req(BigNumeric), opt(Int64).constrained(&HLL_PRECISION)] -> Bytes, BigNumeric),
            sig!([req(String), opt(Int64).constrained(&HLL_PRECISION)] -> Bytes),
            sig!([req(Bytes), opt(Int64).constrained(&HLL_PRECISION)] -> Bytes),
        ],
    },
    HllCountMerge => "hll_count.merge" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bytes] -> Int64)],
    },
    HllCountMergePartial => "hll_count.merge_partial" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bytes] -> Bytes)],
    },
    KeysAddKeyFromRawBytes => "keys.add_key_from_raw_bytes" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        pre: Some(ArgumentCheck::RawKeyType(1)),
        signatures: &[sig!([Bytes, String, Bytes] -> Bytes)],
    },
    KeysKeysetChain => "keys.keyset_chain" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[
            sig!([
                req(String).constrained(&NON_NULL_NON_AGGREGATE),
                req(Bytes).constrained(&NON_NULL_CONSTANT_EXPRESSION),
                req(Bytes),
            ] -> StructKeysetChain),
            sig!([
                req(String).constrained(&NON_NULL_NON_AGGREGATE),
                req(Bytes).constrained(&NON_NULL_CONSTANT_EXPRESSION),
            ] -> StructKeysetChain),
        ],
    },
    KeysKeysetFromJson => "keys.keyset_from_json" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([String] -> Bytes)],
    },
    KeysKeysetLength => "keys.keyset_length" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Bytes] -> Int64)],
    },
    KeysKeysetToJson => "keys.keyset_to_json" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        signatures: &[sig!([Bytes] -> String)],
    },
    KeysNewKeyset => "keys.new_keyset" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        pre: Some(ArgumentCheck::KeysetKeyType(0)),
        volatile: true,
        signatures: &[sig!([String] -> Bytes)],
    },
    KeysNewWrappedKeyset => "keys.new_wrapped_keyset" = Scalar {
        constant_expression: Rejected,
        pre: Some(ArgumentCheck::KeysetKeyType(1)),
        volatile: true,
        signatures: &[sig!([String, String] -> Bytes)],
    },
    KeysRewrapKeyset => "keys.rewrap_keyset" = Scalar {
        constant_expression: Rejected,
        volatile: true,
        signatures: &[sig!([String, String, Bytes] -> Bytes)],
    },
    KeysRotateKeyset => "keys.rotate_keyset" = Scalar {
        constant_expression: Rejected,
        safe: Allowed,
        pre: Some(ArgumentCheck::KeysetKeyType(1)),
        volatile: true,
        signatures: &[sig!([Bytes, String] -> Bytes)],
    },
    KeysRotateWrappedKeyset => "keys.rotate_wrapped_keyset" = Scalar {
        constant_expression: Rejected,
        pre: Some(ArgumentCheck::KeysetKeyType(2)),
        volatile: true,
        signatures: &[sig!([String, Bytes, String] -> Bytes)],
    },
    KllQuantilesExtractFloat64 => "kll_quantiles.extract_float64" = Scalar {
        script_evaluation: Some(Deferred),
        suggestible: false,
        signatures: &[sig!([
            req(Bytes),
            req(Int64).constrained(&KLL_QUANTILE_COUNT),
        ] -> ArrayFloat64)],
    },
    KllQuantilesExtractInt64 => "kll_quantiles.extract_int64" = Scalar {
        signatures: &[sig!([
            req(Bytes),
            req(Int64).constrained(&KLL_QUANTILE_COUNT),
        ] -> ArrayInt64)],
    },
    KllQuantilesExtractPointFloat64 => "kll_quantiles.extract_point_float64" = Scalar {
        script_evaluation: Some(Deferred),
        suggestible: false,
        signatures: &[sig!([req(Bytes), req(Float64).constrained(&KLL_PHI)] -> Float64)],
    },
    KllQuantilesExtractPointInt64 => "kll_quantiles.extract_point_int64" = Scalar {
        signatures: &[sig!([req(Bytes), req(Float64).constrained(&KLL_PHI)] -> Int64)],
    },
    KllQuantilesInitFloat64 => "kll_quantiles.init_float64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        suggestible: false,
        signatures: &[sig!([
            req(Float64),
            opt(Int64).default(DefaultArgument::Int64(1000)).constrained(&NON_NULL_NON_AGGREGATE),
            named_opt(Int64, "weight").default(DefaultArgument::Int64(1)),
        ] -> Bytes)],
    },
    KllQuantilesInitInt64 => "kll_quantiles.init_int64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([
            req(Int64),
            opt(Int64).default(DefaultArgument::Int64(1000)).constrained(&NON_NULL_NON_AGGREGATE),
            named_opt(Int64, "weight").default(DefaultArgument::Int64(1)),
        ] -> Bytes)],
    },
    KllQuantilesMergeFloat64 => "kll_quantiles.merge_float64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        suggestible: false,
        signatures: &[sig!([
            req(Bytes),
            req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
        ] -> ArrayFloat64)],
    },
    KllQuantilesMergeInt64 => "kll_quantiles.merge_int64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([
            req(Bytes),
            req(Int64).constrained(&NOT_AGGREGATE_POSITIVE),
        ] -> ArrayInt64)],
    },
    KllQuantilesMergePartial => "kll_quantiles.merge_partial" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([Bytes] -> Bytes)],
    },
    KllQuantilesMergePointFloat64 => "kll_quantiles.merge_point_float64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        suggestible: false,
        signatures: &[sig!([req(Bytes), req(Float64).constrained(&PERCENTILE)] -> Float64)],
    },
    KllQuantilesMergePointInt64 => "kll_quantiles.merge_point_int64" = Aggregate {
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([req(Bytes), req(Float64).constrained(&PERCENTILE)] -> Int64)],
    },
    MlBagOfWords => "ml.bag_of_words" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: ML_ARRAY_ENCODER,
    },
    MlBucketize => "ml.bucketize" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(Float64),
            req(ArrayAny1),
            opt(Bool).constrained(&NON_NULL_NON_AGGREGATE),
            opt(String).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> String)],
    },
    MlConvertColorSpace => "ml.convert_color_space" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[
            sig!([MlImageFloat64, String] -> MlImageFloat64),
            sig!([MlImageInt64, String] -> MlImageFloat64),
        ],
    },
    MlConvertImageType => "ml.convert_image_type" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([MlImageFloat64] -> MlImageInt64)],
    },
    MlDecodeImage => "ml.decode_image" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([Bytes] -> MlImageFloat64)],
    },
    MlDistance => "ml.distance" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(ArrayAny1),
            req(ArrayAny2),
            opt(String).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> Float64)],
    },
    MlFeatureCross => "ml.feature_cross" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: ML_STRUCT_EXPANSION,
    },
    MlHashBucketize => "ml.hash_bucketize" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(String),
            req(Int64).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> Int64)],
    },
    MlImputer => "ml.imputer" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[
            sig!([req(String), req(String).constrained(&NON_NULL_NON_AGGREGATE)] -> String),
            sig!([req(Float64), req(String).constrained(&NON_NULL_NON_AGGREGATE)] -> Float64),
        ],
    },
    MlLabelEncoder => "ml.label_encoder" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(String),
            opt(Int64).constrained(&ML_VOCABULARY_LIMIT),
            opt(Int64).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> Int64)],
    },
    MlLpNorm => "ml.lp_norm" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(ArrayAny1),
            opt(Float64).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> Float64)],
    },
    MlMaxAbsScaler => "ml.max_abs_scaler" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([Float64] -> Float64)],
    },
    MlMinMaxScaler => "ml.min_max_scaler" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([Float64] -> Float64)],
    },
    MlMultiHotEncoder => "ml.multi_hot_encoder" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: ML_ARRAY_ENCODER,
    },
    MlNgrams => "ml.ngrams" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(ArrayString),
            opt(ArrayInt64).constrained(&NON_NULL_NON_AGGREGATE),
            opt(String).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> ArrayString)],
    },
    MlNormalizer => "ml.normalizer" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([
            req(ArrayAny1),
            opt(Float64).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> ComputedResult)],
    },
    MlOneHotEncoder => "ml.one_hot_encoder" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(String),
            opt(String).constrained(&NON_NULL_NON_AGGREGATE),
            opt(Int64).constrained(&ML_VOCABULARY_LIMIT),
            opt(Int64).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> MlSparse)],
    },
    MlPolynomialExpand => "ml.polynomial_expand" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: ML_STRUCT_EXPANSION,
    },
    MlQuantileBucketize => "ml.quantile_bucketize" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(Float64),
            req(Int64).constrained(&ML_QUANTILE_BUCKET_COUNT),
            opt(String).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> String)],
    },
    MlResizeImage => "ml.resize_image" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[
            sig!([MlImageFloat64, Int64, Int64, Bool] -> MlImageFloat64),
            sig!([MlImageInt64, Int64, Int64, Bool] -> MlImageInt64),
        ],
    },
    MlRobustScaler => "ml.robust_scaler" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(Float64),
            opt(ArrayInt64).constrained(&NON_NULL_NON_AGGREGATE),
            opt(Bool).constrained(&NON_NULL_NON_AGGREGATE),
            opt(Bool).constrained(&NON_NULL_NON_AGGREGATE),
        ] -> Float64)],
    },
    MlStandardScaler => "ml.standard_scaler" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([Float64] -> Float64)],
    },
    MlTfdvValidate => "ml.tfdv_validate" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(Json),
            req(Json),
            opt(String),
            opt(Float64),
            opt(String),
            opt(Float64),
            opt(String),
            opt(ArrayTfdvThreshold),
        ] -> Json)],
    },
    MlTfIdf => "ml.tf_idf" = AnalyticOnly {
        safe_qualified_name: true,
        sql: BIGQUERY_CALL,
        window: Some(UNORDERED_WINDOW),
        final_check: Some(ArgumentCheck::ProductBuiltin),
        signatures: &[sig!([
            req(ArrayString),
            opt(Int64).constrained(&TF_IDF_VOCABULARY_SIZE),
            opt(Int64).constrained(&NOT_AGGREGATE_NON_NEGATIVE),
        ] -> MlSparse)],
    },
    NetHost => "net.host" = Scalar { signatures: &[sig!([String] -> String)] },
    NetIpFromString => "net.ip_from_string" = Scalar { signatures: &[sig!([String] -> Bytes)] },
    NetIpInNet => "net.ip_in_net" = Scalar {
        script_evaluation: Some(Deferred),
        signatures: &[sig!([String, String] -> Bool)],
    },
    NetIpNetMask => "net.ip_net_mask" = Scalar { signatures: &[sig!([Int64, Int64] -> Bytes)] },
    NetIpToString => "net.ip_to_string" = Scalar { signatures: &[sig!([Bytes] -> String)] },
    NetIpTrunc => "net.ip_trunc" = Scalar { signatures: &[sig!([Bytes, Int64] -> Bytes)] },
    NetIpv4FromInt64 => "net.ipv4_from_int64" = Scalar { signatures: &[sig!([Int64] -> Bytes)] },
    NetIpv4ToInt64 => "net.ipv4_to_int64" = Scalar { signatures: &[sig!([Bytes] -> Int64)] },
    NetPublicSuffix => "net.public_suffix" = Scalar { signatures: &[sig!([String] -> String)] },
    NetRegDomain => "net.reg_domain" = Scalar { signatures: &[sig!([String] -> String)] },
    NetSafeIpFromString => "net.safe_ip_from_string" = Scalar {
        signatures: &[sig!([String] -> Bytes)],
    },
    ObjFetchMetadata => "obj.fetch_metadata" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[sig!([ObjectRef] -> ObjectRef), sig!([ArrayObjectRef] -> ArrayObjectRef)],
    },
    ObjGetAccessUrl => "obj.get_access_url" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([ObjectRef, String] -> Json),
            sig!([ObjectRef, String, Interval] -> Json),
            sig!([req(ArrayObjectRef), req(String), opt(Interval)] -> ArrayJson),
        ],
    },
    ObjGetReadUrl => "obj.get_read_url" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([ObjectRef] -> ObjectReadUrl),
            sig!([ArrayObjectRef] -> ArrayObjectReadUrl),
        ],
    },
    ObjMakeRef => "obj.make_ref" = Scalar {
        constant_expression: Unavailable,
        sql: BIGQUERY_CALL,
        signatures: &[
            sig!([
                req(String),
                pos_or_named(String, "authorizer"),
                named_opt(String, "version"),
            ] -> ObjectRef),
            sig!([
                req(String),
                pos_or_named(String, "authorizer"),
                named_opt(String, "version"),
                named_opt(Json, "details"),
            ] -> ObjectRef),
            sig!([Json] -> ObjectRef),
            sig!([ObjectRef, String] -> ObjectRef),
        ],
    },
    InternalAdd => "$add" = Operator {
        sql: INFIX.named("+"),
        signatures: &[
            sig!([Int64, Int64] -> Int64),
            sig!([Float64, Float64] -> Float64, FloatingPoint),
            sig!([Numeric, Numeric] -> Numeric, Numeric),
            sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Date, Int64] -> Date),
            sig!([Int64, Date] -> Date),
            sig!([Timestamp, Interval] -> Timestamp),
            sig!([Interval, Timestamp] -> Timestamp),
            sig!([Date, Interval] -> Datetime),
            sig!([Interval, Date] -> Datetime),
            sig!([Datetime, Interval] -> Datetime),
            sig!([Interval, Datetime] -> Datetime),
            sig!([Interval, Interval] -> Interval),
        ],
    },
    InternalAnd => "$and" = Operator {
        sql: INFIX,
        signatures: &[sig!([req(Bool), rep(Bool)] -> Bool)],
    },
    InternalArrayAtOffset => "$array_at_offset" = Scalar {
        sql: CALL.named("array[offset()]"),
        array_element_arguments: &[0],
    },
    InternalArrayAtOrdinal => "$array_at_ordinal" = Scalar {
        sql: CALL.named("array[ordinal()]"),
        array_element_arguments: &[0],
    },
    InternalBetween => "$between" = Operator {
        sql: OPERATOR.render(Render::Between),
        post: Some(ArgumentCheck::Ordering("BETWEEN")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1, Any1] -> Bool)],
    },
    InternalBitwiseAnd => "$bitwise_and" = Operator {
        sql: INFIX.named("&"),
        signatures: BITWISE_BINARY,
    },
    InternalBitwiseLeftShift => "$bitwise_left_shift" = Operator {
        sql: INFIX.named("<<"),
        signatures: BITWISE_SHIFT,
    },
    InternalBitwiseNot => "$bitwise_not" = Operator {
        sql: OPERATOR.named("~").render(Render::PreUnary("~")),
        signatures: &[sig!([Int64] -> Int64), sig!([Bytes] -> Bytes)],
    },
    InternalBitwiseOr => "$bitwise_or" = Operator {
        sql: INFIX.named("|"),
        signatures: BITWISE_BINARY,
    },
    InternalBitwiseRightShift => "$bitwise_right_shift" = Operator {
        sql: INFIX.named(">>"),
        signatures: BITWISE_SHIFT,
    },
    InternalBitwiseXor => "$bitwise_xor" = Operator {
        sql: INFIX.named("^"),
        signatures: BITWISE_BINARY,
    },
    InternalCaseNoValue => "$case_no_value" = Scalar {
        sql: CALL.named("case"),
        collation_propagation: CaseResults,
    },
    InternalCaseWithValue => "$case_with_value" = Scalar {
        sql: CALL.named("case"),
        collation: OperatesOnCaseComparands,
        collation_propagation: CaseWithValueResults,
    },
    InternalConcatOp => "$concat_op" = Operator {
        sql: INFIX.named("||"),
        pre: Some(ArgumentCheck::PathConcatenation),
        signatures: &[
            sig!([req(String).concat_coercible(), rep(String).concat_coercible()] -> String),
            sig!([req(Bytes), rep(Bytes)] -> Bytes),
            sig!([req(ArrayAny1), rep(ArrayAny1)] -> ArrayAny1),
            sig!([req(GraphPath), rep(GraphPath)] -> GraphPath),
        ],
    },
    InternalCountStar => "$count_star" = Aggregate {
        sql: CALL.named("count(*)"),
        window: Some(AGGREGATE_WINDOW),
        signatures: &[sig!([] -> Int64)],
    },
    InternalDifferentialPrivacyApproxCountDistinct => "$differential_privacy_approx_count_distinct" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("approx_count_distinct"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            req(Any1).constrained(&SUPPORTS_GROUPING),
            named_opt(DifferentialPrivacyCountDistinctContributionBoundingStrategy, "contribution_bounding_strategy"),
            named_opt(Int64, "max_contributions_per_group"),
        ] -> Int64)],
    },
    InternalDifferentialPrivacyApproxQuantiles => "$differential_privacy_approx_quantiles" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("approx_quantiles"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            req(Float64),
            req(Int64),
            named_opt(StructFloat64Pair, "contribution_bounds_per_row").required().constrained(&LITERAL_OR_PARAMETER),
        ] -> ArrayFloat64)],
    },
    InternalDifferentialPrivacyAvg => "$differential_privacy_avg" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("avg"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req(Float64),
                named_opt(StructFloat64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
            ] -> Float64),
            sig!([
                req(Numeric),
                named_opt(StructNumericPair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
            ] -> Numeric, Numeric),
        ],
        report_signatures: &[sig!([
            req(Float64),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            named_opt(StructFloat64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyCount => "$differential_privacy_count" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("count"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            req(Any2),
            named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Int64)],
        report_signatures: &[sig!([
            req(Any2),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyCountStar => "$differential_privacy_count_star" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("count(*)"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Int64)],
        report_signatures: &[sig!([
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyPercentileCont => "$differential_privacy_percentile_cont" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("percentile_cont"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            req(Float64),
            req(Float64).constrained(&PERCENTILE),
            named_opt(StructFloat64Pair, "contribution_bounds_per_row").constrained(&LITERAL_OR_PARAMETER),
        ] -> Float64)],
    },
    InternalDifferentialPrivacyStddevPop => "$differential_privacy_stddev_pop" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("stddev_pop"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW,
    },
    InternalDifferentialPrivacySum => "$differential_privacy_sum" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("sum"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req(Int64),
                named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
            ] -> Int64),
            sig!([
                req(Float64),
                named_opt(StructFloat64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
            ] -> Float64),
            sig!([
                req(Numeric),
                named_opt(StructNumericPair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
            ] -> Numeric, Numeric),
        ],
        report_signatures: &[sig!([
            req(Int64),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            named_opt(StructInt64Pair, "contribution_bounds_per_group").constrained(&LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyVarPop => "$differential_privacy_var_pop" = Aggregate {
        sql: DIFFERENTIAL_PRIVACY.named("var_pop"),
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW,
    },
    InternalDivide => "$divide" = Operator {
        sql: INFIX.named("/"),
        signatures: &[
            sig!([Float64, Float64] -> Float64),
            sig!([Numeric, Numeric] -> Numeric, Numeric),
            sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Interval, Int64] -> Interval),
        ],
    },
    InternalEqual => "$equal" = Operator {
        sql: INFIX.named("=").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Equality("Equality")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalExtract => "$extract" = Operator {
        sql: CALL.named("extract").render(Render::Extract(None)),
        signatures: &[
            sig!([Date, DatePart] -> Int64),
            sig!([req(Timestamp), req(DatePart), opt(String)] -> Int64),
            sig!([Datetime, DatePart] -> Int64),
            sig!([Time, DatePart] -> Int64),
            sig!([Interval, DatePart] -> Int64),
        ],
    },
    InternalExtractDate => "$extract_date" = Operator {
        sql: CALL.named("extract").render(Render::Extract(Some("DATE"))),
        signatures: &[sig!([req(Timestamp), opt(String)] -> Date), sig!([Datetime] -> Date)],
    },
    InternalExtractDatetime => "$extract_datetime" = Operator {
        sql: CALL.named("extract").render(Render::Extract(Some("DATETIME"))),
        signatures: &[sig!([req(Timestamp), opt(String)] -> Datetime)],
    },
    InternalExtractTime => "$extract_time" = Operator {
        sql: CALL.named("extract").render(Render::Extract(Some("TIME"))),
        signatures: &[sig!([req(Timestamp), opt(String)] -> Time), sig!([Datetime] -> Time)],
    },
    InternalGreater => "$greater" = Operator {
        sql: INFIX.named(">").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Ordering("Greater than")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalGreaterOrEqual => "$greater_or_equal" = Operator {
        sql: INFIX.named(">=").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Ordering("Greater than")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalIn => "$in" = Operator {
        sql: OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None)),
        post: Some(ArgumentCheck::Equality("IN")),
        collation: Operates,
        signatures: &[sig!([req(Any1), rep(Any1)] -> Bool)],
    },
    InternalInArray => "$in_array" = Operator {
        sql: OPERATOR.named("in unnest").no_match(NoMatch::InlineOverAnArray(None)),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: &[sig!([Any1, ArrayAny1] -> Bool)],
    },
    InternalInterval => "$interval" = Scalar { signatures: &[sig!([Int64, DatePart] -> Interval)] },
    InternalIsDistinctFrom => "$is_distinct_from" = Operator {
        sql: INFIX,
        post: Some(ArgumentCheck::Grouping("Grouping")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalIsFalse => "$is_false" = Operator {
        sql: OPERATOR.render(Render::PostUnary(" IS FALSE")),
        signatures: &[sig!([Bool] -> Bool)],
    },
    InternalIsNotDistinctFrom => "$is_not_distinct_from" = Operator {
        sql: INFIX,
        post: Some(ArgumentCheck::Grouping("Grouping")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalIsNull => "$is_null" = Operator {
        sql: OPERATOR.render(Render::PostUnary(" IS NULL")),
        signatures: &[sig!([Any1] -> Bool)],
    },
    InternalIsTrue => "$is_true" = Operator {
        sql: OPERATOR.render(Render::PostUnary(" IS TRUE")),
        signatures: &[sig!([Bool] -> Bool)],
    },
    InternalLess => "$less" = Operator {
        sql: INFIX.named("<").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Ordering("Less than")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalLessOrEqual => "$less_or_equal" = Operator {
        sql: INFIX.named("<=").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Ordering("Less than")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalLike => "$like" = Operator {
        sql: INFIX.no_match(NoMatch::Inline),
        collation: Operates,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    InternalLikeAll => "$like_all" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None)),
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalLikeAllArray => "$like_all_array" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.named("like all unnest").no_match(NoMatch::InlineOverAnArray(None)),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalLikeAny => "$like_any" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.no_match(NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME"))),
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalLikeAnyArray => "$like_any_array" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.named("like any unnest").no_match(NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST"))),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalMakeArray => "$make_array" = Scalar {
        constant_expression: ArrayLiteralOnly,
        column_default: true,
        wraps_array_result: true,
    },
    InternalMultiply => "$multiply" = Operator {
        sql: INFIX.named("*"),
        signatures: &[
            sig!([Int64, Int64] -> Int64),
            sig!([Float64, Float64] -> Float64, FloatingPoint),
            sig!([Numeric, Numeric] -> Numeric, Numeric),
            sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Interval, Int64] -> Interval),
            sig!([Int64, Interval] -> Interval),
        ],
    },
    InternalNot => "$not" = Operator {
        sql: OPERATOR.render(Render::PreUnary("NOT ")),
        signatures: &[sig!([Bool] -> Bool)],
    },
    InternalNotEqual => "$not_equal" = Operator {
        sql: INFIX.named("!=").no_match(NoMatch::Inline),
        post: Some(ArgumentCheck::Equality("Inequality")),
        collation: Operates,
        signatures: &[sig!([Any1, Any1] -> Bool)],
    },
    InternalNotLikeAll => "$not_like_all" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None)),
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalNotLikeAllArray => "$not_like_all_array" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.named("not like all unnest").no_match(NoMatch::InlineOverAnArray(None)),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalNotLikeAny => "$not_like_any" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.no_match(NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME"))),
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalNotLikeAnyArray => "$not_like_any_array" = Operator {
        constant_expression: StatementOrClause,
        sql: OPERATOR.named("not like any unnest").no_match(NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST"))),
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalOr => "$or" = Operator {
        sql: INFIX,
        signatures: &[sig!([req(Bool), rep(Bool)] -> Bool)],
    },
    InternalProtoMapAtKey => "$proto_map_at_key" = Scalar { script_evaluation: Some(Unsupported) },
    InternalSafeArrayAtOffset => "$safe_array_at_offset" = Scalar {
        sql: CALL.named("array[safe_offset()]"),
        array_element_arguments: &[0],
    },
    InternalSafeArrayAtOrdinal => "$safe_array_at_ordinal" = Scalar {
        sql: CALL.named("array[safe_ordinal()]"),
        array_element_arguments: &[0],
    },
    InternalSafeProtoMapAtKey => "$safe_proto_map_at_key" = Scalar {
        script_evaluation: Some(Unsupported),
    },
    InternalSubscript => "$subscript" = Operator {
        sql: OPERATOR.no_match(NoMatch::Subscript),
        signatures: &[sig!([Json, Int64] -> Json), sig!([Json, String] -> Json)],
    },
    InternalSubtract => "$subtract" = Operator {
        sql: INFIX.named("-"),
        signatures: &[
            sig!([Int64, Int64] -> Int64),
            sig!([Numeric, Numeric] -> Numeric, Numeric),
            sig!([BigNumeric, BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Float64, Float64] -> Float64, FloatingPoint),
            sig!([Date, Int64] -> Date),
            sig!([Date, Date] -> Interval),
            sig!([Timestamp, Timestamp] -> Interval),
            sig!([Datetime, Datetime] -> Interval),
            sig!([Time, Time] -> Interval),
            sig!([Timestamp, Interval] -> Timestamp),
            sig!([Date, Interval] -> Datetime),
            sig!([Datetime, Interval] -> Datetime),
            sig!([Interval, Interval] -> Interval),
        ],
    },
    InternalUnaryMinus => "$unary_minus" = Operator {
        sql: OPERATOR.named("-").render(Render::PreUnary("-")),
        coercible: false,
        signatures: &[
            sig!([Int64] -> Int64),
            sig!([Float64] -> Float64),
            sig!([Numeric] -> Numeric, Numeric),
            sig!([BigNumeric] -> BigNumeric, BigNumeric),
            sig!([Interval] -> Interval, Interval),
        ],
    },
}

#[cfg(test)]
mod tests {
    use super::BuiltinFunction;

    #[test]
    fn every_name_and_alias_finds_its_function_in_any_case() {
        for &function in BuiltinFunction::ALL {
            let callable = Some(function).filter(|function| !function.is_internal());
            for name in [function.name()]
                .iter()
                .chain(function.definition().aliases)
            {
                assert_eq!(BuiltinFunction::by_name(name), Some(function));
                let upper = name.to_ascii_uppercase();
                assert_eq!(BuiltinFunction::lookup(&[&upper]), Some(function));
                assert_eq!(BuiltinFunction::lookup_by_name_or_alias(&upper), callable);
            }
        }
    }
}
