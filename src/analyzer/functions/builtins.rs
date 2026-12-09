use crate::ascii;
use crate::function::{
    ArgumentCardinality, ArgumentCheck, BuiltinArgumentNameKind, BuiltinArgumentType,
    BuiltinConstantExpressionSupport, CollationPropagation, CollationUse, Dispatch, FunctionKind,
    OptionConstantExpressionSupport, SafeErrorMode, SpecialArgumentFamily, WindowOrdering,
    WindowSupport,
};
use crate::lexer::keyword::{str_eq, str_lt};

use super::constraint::{ArgConstraint, Comparability};
use super::signature::{
    CALL, Constraint, DefaultArgument, NoMatch, Param, Render, Signature, Sql, concat_coercible,
    constrained, named_opt, opt, pos_named, pos_or_named, rep, req, sig,
};

const MUST_BE_LITERAL_OR_PARAMETER: ArgConstraint = ArgConstraint {
    not_aggregate: true,
    ..ArgConstraint::NONE
};

const JSON_STRIP_NULLS_FLAG: ArgConstraint = ArgConstraint {
    allow_catalog_constant: true,
    ..MUST_BE_LITERAL_OR_PARAMETER
};

const NON_NULL: ArgConstraint = ArgConstraint {
    non_null: true,
    ..ArgConstraint::NONE
};

const NON_NULL_NON_AGGREGATE: ArgConstraint = ArgConstraint {
    not_aggregate: true,
    ..NON_NULL
};

const MUST_BE_CONSTANT_EXPRESSION: ArgConstraint = ArgConstraint {
    must_be_constant_expression: true,
    ..ArgConstraint::NONE
};

const NON_NULL_CONSTANT_EXPRESSION: ArgConstraint = ArgConstraint {
    non_null: true,
    ..MUST_BE_CONSTANT_EXPRESSION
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

const AGGREGATE_WINDOW: WindowSupport = WindowSupport {
    ordering: WindowOrdering::Optional,
    framing: true,
    null_handling: false,
};

const ENCRYPT: &[Signature] = &[
    sig!([req!(Bytes), req!(String), req!(String)] -> Bytes),
    sig!([req!(Bytes), req!(Bytes), req!(Bytes)] -> Bytes),
    sig!([req!(StructKeysetChain), req!(String), req!(String)] -> Bytes),
    sig!([req!(StructKeysetChain), req!(Bytes), req!(Bytes)] -> Bytes),
];

const DECRYPT_STRING: &[Signature] = &[
    sig!([req!(Bytes), req!(Bytes), req!(String)] -> String),
    sig!([req!(StructKeysetChain), req!(Bytes), req!(String)] -> String),
];

const DECRYPT_BYTES: &[Signature] = &[
    sig!([req!(Bytes), req!(Bytes), req!(Bytes)] -> Bytes),
    sig!([req!(StructKeysetChain), req!(Bytes), req!(Bytes)] -> Bytes),
];

const FPE: &[Signature] = &[sig!([req!(Bytes), req!(ArrayInt64), opt!(Bytes)] -> ArrayInt64)];

const DLP_CRYPT: &[Signature] =
    &[sig!([req!(StructDlpKeyChain), req!(String), req!(String), opt!(String)] -> String)];

const AI_GENERATE_SCALAR: &[Signature] = &[sig!([
    Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Arbitrary, "prompt") },
    constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
    constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
    constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
    constrained(named_opt!(String, "request_type"), &MUST_BE_LITERAL_OR_PARAMETER),
] -> ProductResult)];

const DOUBLE_TO_DOUBLE: &[Signature] = &[sig!([req!(Float64)] -> Float64)];

const DECIMAL_UNARY: &[Signature] = &[
    sig!([req!(Float64)] -> Float64),
    sig!([req!(Numeric)] -> Numeric, Numeric),
    sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
];

const CEIL_FLOOR: &[Signature] = &[
    sig!([req!(Float32)] -> Float32),
    sig!([req!(Float64)] -> Float64),
    sig!([req!(Numeric)] -> Numeric, Numeric),
    sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
];

const TRIM_LIKE: &[Signature] = &[
    sig!([req!(String), opt!(String)] -> String),
    sig!([req!(Bytes), req!(Bytes)] -> Bytes),
];

const PAD: &[Signature] = &[
    sig!([req!(String), req!(Int64), opt!(String)] -> String),
    sig!([req!(Bytes), req!(Int64), opt!(Bytes)] -> Bytes),
];

const VALUE_AND_COUNT: &[Signature] = &[
    sig!([req!(String), req!(Int64)] -> String),
    sig!([req!(Bytes), req!(Int64)] -> Bytes),
];

const DIGEST: &[Signature] = &[sig!([req!(Bytes)] -> Bytes), sig!([req!(String)] -> Bytes)];

const DIV_MOD: &[Signature] = &[
    sig!([req!(Int64), req!(Int64)] -> Int64),
    sig!([req!(Uint64), req!(Uint64)] -> Uint64),
    sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
    sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
];

const BUCKET_DATE: Signature = sig!([req!(Date), req!(Interval), opt!(Date)] -> Date);
const BUCKET_DATETIME: Signature =
    sig!([req!(Datetime), req!(Interval), opt!(Datetime)] -> Datetime);
const BUCKET_TIMESTAMP: Signature =
    sig!([req!(Timestamp), req!(Interval), opt!(Timestamp)] -> Timestamp);
const ALIAS_BUCKET_DATE: Signature = sig!([req!(Date), req!(Interval), opt!(Date)] -> Date, NoLiteralOrParameterStringAtFirstOrThird);
const ALIAS_BUCKET_DATETIME: Signature = sig!(
    [req!(Datetime), req!(Interval), opt!(Datetime)] -> Datetime,
    NoLiteralOrParameterStringAtFirstOrThird
);
const ALIAS_BUCKET_TIMESTAMP: Signature = sig!(
    [req!(Timestamp), req!(Interval), opt!(Timestamp)] -> Timestamp,
    NoLiteralOrParameterStringAtFirstOrThird
);

const TEMPORAL_BUCKET_DATE_FIRST: &[Signature] =
    &[BUCKET_DATE, ALIAS_BUCKET_DATETIME, ALIAS_BUCKET_TIMESTAMP];
const TEMPORAL_BUCKET_DATETIME_FIRST: &[Signature] =
    &[BUCKET_DATETIME, ALIAS_BUCKET_DATE, ALIAS_BUCKET_TIMESTAMP];
const TEMPORAL_BUCKET_TIMESTAMP_FIRST: &[Signature] =
    &[BUCKET_TIMESTAMP, ALIAS_BUCKET_DATETIME, ALIAS_BUCKET_DATE];

const BYTES_TO_INT64: &[Signature] = &[sig!([req!(Bytes)] -> Int64)];

const BYTES_TO_BYTES: &[Signature] = &[sig!([req!(Bytes)] -> Bytes)];

const BY_EXTREME: &[Signature] = &[sig!([
    req!(Any1),
    constrained(req!(Any2), &COMPARABLE),
] -> Any1)];

const BIVARIATE_STATISTIC: &[Signature] = &[
    sig!([req!(Numeric), req!(Numeric)] -> Float64, Numeric),
    sig!([req!(BigNumeric), req!(BigNumeric)] -> Float64, BigNumeric),
    sig!([req!(Float64), req!(Float64)] -> Float64),
];

const UNARY_STATISTIC: &[Signature] = &[
    sig!([req!(Numeric)] -> Float64, Numeric),
    sig!([req!(BigNumeric)] -> Float64, BigNumeric),
    sig!([req!(Float64)] -> Float64),
];

const DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW: &[Signature] = &[sig!([
    req!(Float64),
    constrained(named_opt!(StructFloat64Pair, "contribution_bounds_per_row"), &MUST_BE_LITERAL_OR_PARAMETER),
] -> Float64)];

const DIFFERENTIAL_PRIVACY_REPORT_FORMAT: Param = Param {
    cardinality: ArgumentCardinality::Required,
    ..named_opt!(String, "report_format")
};

const BITWISE_AGGREGATE: &[Signature] = &[
    sig!([req!(Int32)] -> Int32),
    sig!([req!(Int64)] -> Int64),
    sig!([req!(Uint32)] -> Uint32),
    sig!([req!(Uint64)] -> Uint64),
];

const BITWISE_BINARY: &[Signature] = &[
    sig!([req!(Int32), req!(Int32)] -> Int32),
    sig!([req!(Int64), req!(Int64)] -> Int64),
    sig!([req!(Uint32), req!(Uint32)] -> Uint32),
    sig!([req!(Uint64), req!(Uint64)] -> Uint64),
    sig!([req!(Bytes), req!(Bytes)] -> Bytes),
];

const BITWISE_SHIFT: &[Signature] = &[
    sig!([req!(Int32), req!(Int64)] -> Int32),
    sig!([req!(Int64), req!(Int64)] -> Int64),
    sig!([req!(Uint32), req!(Int64)] -> Uint32),
    sig!([req!(Uint64), req!(Int64)] -> Uint64),
    sig!([req!(Bytes), req!(Int64)] -> Bytes),
];

const EQUALITY: &[Signature] = &[
    sig!([req!(Any1), req!(Any1)] -> Bool),
    sig!([req!(Int64), req!(Uint64)] -> Bool),
    sig!([req!(Uint64), req!(Int64)] -> Bool),
];

const COMPARISON: &[Signature] = &[sig!([req!(Any1), req!(Any1)] -> Bool)];

const LOGICAL_VARIADIC: &[Signature] = &[sig!([req!(Bool), rep!(Bool)] -> Bool)];

const LIKE_EXPR_LIST: &[Signature] = &[
    sig!([req!(String), rep!(String)] -> Bool),
    sig!([req!(Bytes), rep!(Bytes)] -> Bool),
];

const LIKE_EXPR_ARRAY: &[Signature] = &[
    sig!([req!(String), req!(ArrayString)] -> Bool),
    sig!([req!(Bytes), req!(ArrayBytes)] -> Bool),
];

const ANY_TO_SAME_TYPE: &[Signature] = &[sig!([req!(Any1)] -> Any1)];

const ARRAY_TO_SAME_ARRAY: &[Signature] = &[sig!([req!(ArrayAny1)] -> ArrayAny1)];

const INPUT_ARRAY_TO_ELEMENT: &[Signature] =
    &[sig!([pos_named!(ArrayAny1, "input_array")] -> Any1)];

const ARRAY_SEARCH_PAIR_TO_BOOL: &[Signature] = &[sig!([
    pos_named!(ArrayAny1, "array_to_search"),
    pos_named!(ArrayAny1, "search_values")
] -> Bool)];

const TEXT_TO_INT64: &[Signature] = &[sig!([req!(String)] -> Int64), sig!([req!(Bytes)] -> Int64)];

const JSON_TO_BOOL: &[Signature] = &[sig!([req!(Json)] -> Bool)];

const STRING_TO_INT64: &[Signature] = &[sig!([req!(String)] -> Int64)];

const SAME_TYPE_VARARGS: &[Signature] = &[sig!([rep!(Any1)] -> Any1)];

const VECTOR_DISTANCE: &[Signature] = &[
    sig!([req!(ArrayFloat64), req!(ArrayFloat64)] -> Float64),
    sig!([req!(ArraySparseInt64), req!(ArraySparseInt64)] -> Float64),
    sig!([req!(ArraySparseString), req!(ArraySparseString)] -> Float64),
];

const ANY_TO_INT64: &[Signature] = &[sig!([req!(Any1)] -> Int64)];

const NO_ARGS_TO_FLOAT64: &[Signature] = &[sig!([] -> Float64)];

const TEMPORAL_SHIFT_DATE_FIRST: &[Signature] = &[
    sig!([req!(Date), req!(Int64), req!(DatePart)] -> Date),
    sig!([req!(Datetime), req!(Int64), req!(DatePart)] -> Datetime, NoLiteralOrParameterStringAtFirst),
    sig!([req!(Timestamp), req!(Int64), req!(DatePart)] -> Timestamp, NoLiteralOrParameterStringAtFirst),
];

const TEMPORAL_SHIFT_DATETIME_FIRST: &[Signature] = &[
    sig!([req!(Datetime), req!(Int64), req!(DatePart)] -> Datetime),
    sig!([req!(Timestamp), req!(Int64), req!(DatePart)] -> Timestamp, NoLiteralOrParameterStringAtFirst),
];

const NO_ARGS_TO_INT64: &[Signature] = &[sig!([] -> Int64)];

const TEXT_PAIR_TO_BOOL: &[Signature] = &[
    sig!([req!(String), req!(String)] -> Bool),
    sig!([req!(Bytes), req!(Bytes)] -> Bool),
];

const NON_NULL_ANY_TO_SAME_TYPE: &[Signature] =
    &[sig!([constrained(req!(Any1), &NON_NULL)] -> Any1)];

const STRING_TO_BYTES: &[Signature] = &[sig!([req!(String)] -> Bytes)];

const NO_ARGS_TO_STRING: &[Signature] = &[sig!([] -> String)];

const SAME_TYPE_PAIR: &[Signature] = &[sig!([req!(Any1), req!(Any1)] -> Any1)];

const JSON_TO_INT64: &[Signature] = &[sig!([req!(Json)] -> Int64)];

const LITERAL_OR_PARAMETER_INT64_TO_BOOL: &[Signature] =
    &[sig!([constrained(req!(Int64), &MUST_BE_LITERAL_OR_PARAMETER)] -> Bool)];

const FLOAT64_TO_BOOL: &[Signature] = &[sig!([req!(Float64)] -> Bool)];

const JSON_PATH_TO_SAME_TYPE: &[Signature] = &[
    sig!([req!(String), constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> String),
    sig!([req!(Json), constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> Json),
];

const JSON_PATH_TO_SAME_TYPE_ARRAY: &[Signature] = &[
    sig!([req!(String), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> ArrayString),
    sig!([req!(Json), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> ArrayJson),
];

const JSON_PATH_TO_STRING: &[Signature] = &[
    sig!([req!(String), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> String),
    sig!([req!(Json), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> String),
];

const JSON_PATH_TO_STRING_ARRAY: &[Signature] = &[
    sig!([req!(String), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> ArrayString),
    sig!([req!(Json), constrained(opt!(String), &MUST_BE_CONSTANT_EXPRESSION)] -> ArrayString),
];

const JSON_TO_STRING: &[Signature] = &[sig!([req!(Json)] -> String)];

const INTERVAL_TO_INTERVAL: &[Signature] = &[sig!([req!(Interval)] -> Interval)];

const OFFSET_WITH_DEFAULT: &[Signature] =
    &[sig!([req!(Any1), constrained(opt!(Int64), &NON_NULL_NON_AGGREGATE), opt!(Any1)] -> Any1)];

const BOOL_TO_BOOL: &[Signature] = &[sig!([req!(Bool)] -> Bool)];

const TEXT_TO_SAME_TYPE: &[Signature] =
    &[sig!([req!(String)] -> String), sig!([req!(Bytes)] -> Bytes)];

const STRING_WITH_NORMALIZE_MODE: &[Signature] =
    &[sig!([req!(String), opt!(NormalizeMode)] -> String)];

const DECIMAL_BINARY: &[Signature] = &[
    sig!([req!(Float64), req!(Float64)] -> Float64),
    sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
    sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
];

const RANGE_TO_BOUND: &[Signature] = &[sig!([req!(RangeAny1)] -> Any1)];

const TEXT_TRIPLE_TO_SAME_TYPE: &[Signature] = &[
    sig!([req!(String), req!(String), req!(String)] -> String),
    sig!([req!(Bytes), req!(Bytes), req!(Bytes)] -> Bytes),
];

const ARITHMETIC_BINARY: &[Signature] = &[
    sig!([req!(Int64), req!(Int64)] -> Int64),
    sig!([req!(Uint64), req!(Uint64)] -> Uint64),
    sig!([req!(Float64), req!(Float64)] -> Float64, FloatingPoint),
    sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
    sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
];

const BYTES_TO_STRING: &[Signature] = &[sig!([req!(Bytes)] -> String)];

const STRING_TO_STRING: &[Signature] = &[sig!([req!(String)] -> String)];

const TIME_SHIFT_BY_PART: &[Signature] = &[sig!([req!(Time), req!(Int64), req!(DatePart)] -> Time)];

const TEMPORAL_SHIFT_TIMESTAMP_FIRST: &[Signature] = &[
    sig!([req!(Timestamp), req!(Int64), req!(DatePart)] -> Timestamp),
    sig!([req!(Datetime), req!(Int64), req!(DatePart)] -> Datetime, NoLiteralOrParameterStringAtFirst),
];

const INT64_TO_TIMESTAMP: &[Signature] = &[sig!([req!(Int64)] -> Timestamp)];

const TIMESTAMP_TO_INT64: &[Signature] = &[sig!([req!(Timestamp)] -> Int64)];

const GEOGRAPHY_TO_GEOGRAPHY: &[Signature] = &[sig!([req!(Geography)] -> Geography)];

const GEOGRAPHY_TO_BOOL: &[Signature] = &[sig!([req!(Geography)] -> Bool)];

const GEOGRAPHY_TO_INT64: &[Signature] = &[sig!([req!(Geography)] -> Int64)];

const GEOGRAPHY_TO_FLOAT64: &[Signature] = &[sig!([req!(Geography)] -> Float64)];

const GEOGRAPHY_TO_STRING: &[Signature] = &[sig!([req!(Geography)] -> String)];

const GEOGRAPHY_TO_BOUNDING_BOX: &[Signature] = &[sig!([req!(Geography)] -> GeographyBoundingBox)];

const GEOGRAPHY_WITH_PRECISION_TO_STRING: &[Signature] =
    &[sig!([req!(Geography), opt!(Int64)] -> String)];

const GEOGRAPHY_MEASURE: &[Signature] = &[sig!([req!(Geography), opt!(Bool)] -> Float64)];

const GEOGRAPHY_AND_FLOAT64_TO_GEOGRAPHY: &[Signature] =
    &[sig!([req!(Geography), req!(Float64)] -> Geography)];

const GEOGRAPHY_PAIR_TO_BOOL: &[Signature] = &[sig!([req!(Geography), req!(Geography)] -> Bool)];

const GEOGRAPHY_PAIR_TO_FLOAT64: &[Signature] =
    &[sig!([req!(Geography), req!(Geography)] -> Float64)];

const GEOGRAPHY_PAIR_TO_GEOGRAPHY: &[Signature] =
    &[sig!([req!(Geography), req!(Geography)] -> Geography)];

const GEOGRAPHY_PAIR_MEASURE: &[Signature] =
    &[sig!([req!(Geography), req!(Geography), opt!(Bool)] -> Float64)];

const GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY: &[Signature] = &[
    sig!([req!(Geography), req!(Geography)] -> Geography),
    sig!([req!(ArrayGeography)] -> Geography),
];

const INT64_OR_TIMESTAMP_TO_TIMESTAMP: &[Signature] = &[
    sig!([req!(Int64)] -> Timestamp),
    sig!([req!(Timestamp)] -> Timestamp, NoStringLiterals),
];

const ML_ARRAY_ENCODER: &[Signature] = &[sig!([
    req!(ArrayString),
    constrained(opt!(Int64), &ML_VOCABULARY_LIMIT),
    constrained(opt!(Int64), &NON_NULL_NON_AGGREGATE),
] -> MlSparse)];

const ML_STRUCT_EXPANSION: &[Signature] =
    &[sig!([req!(StructAny), constrained(opt!(Int64), &ML_EXPANSION_DEGREE)] -> ProductResult)];

const fn extract_sql(explicit: Option<&'static str>) -> Sql {
    Sql {
        name: match explicit {
            Some(_) => Some("extract"),
            None => None,
        },
        render: Render::Extract(explicit),
        ..CALL
    }
}

const fn is_ascii_lowercase(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] > 0x7f || bytes[at] >= b'A' && bytes[at] <= b'Z' {
            return false;
        }
        at += 1;
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptEvaluation {
    Fold,
    Deferred,
    NonScalar,
    Unsupported,
}

macro_rules! builtin_functions {
    ($($variant:ident => $name:literal = $dispatch:ident {
        constant_expression: $constant_expression:ident,
        safe: $safe:ident,
        $(safe_qualified_name: $safe_qualified_name:expr,)?
        script_evaluation: $script_evaluation:ident,
        $(sql: $sql:expr,)?
        $(window: $window:expr,)?
        $(coercible: $coercible:expr,)?
        $(distinct: $distinct:expr,)?
        $(refuses_distinct_by_name: $refuses_distinct_by_name:expr,)?
        $(match_row_number_order: $match_row_number_order:expr,)?
        $(order_by_arguments: $order_by_arguments:expr,)?
        $(having_modifier: $having_modifier:expr,)?
        $(where_modifier: $where_modifier:expr,)?
        $(group_by_modifier: $group_by_modifier:expr,)?
        $(pre: $pre:expr,)?
        $(post: $post:expr,)?
        $(final_check: $final_check:expr,)?
        $(collation: $collation:ident,)?
        $(collation_propagation: $collation_propagation:ident,)?
        $(wraps_array_result: $wraps:expr,)?
        $(array_element_arguments: $elements:expr,)?
        $(graph_scalar: $graph:expr,)?
        $(aliases: &[$($alias:literal),* $(,)?],)?
        $(volatile: $volatile:expr,)?
        $(suggestible: $suggestible:expr,)?
        $(special_args: $special_args:expr,)?
        $(signatures: $signatures:expr,)?
        $(report_signatures: $report_signatures:expr,)?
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

            const BY_NAME: &'static [Self] = &{
                let mut functions = [$(Self::$variant),+];
                let mut at = 1;
                while at < functions.len() {
                    let mut insertion = at;
                    while insertion > 0
                        && str_lt(functions[insertion].name(), functions[insertion - 1].name())
                    {
                        functions.swap(insertion - 1, insertion);
                        insertion -= 1;
                    }
                    at += 1;
                }
                functions
            };

            /// The lower-case registered name, such as `count`, `net.host` or `$add`.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),+
                }
            }

            /// Whether the function is scalar, aggregate or analytic-only.
            pub const fn kind(self) -> FunctionKind {
                match self {
                    $(Self::$variant => Dispatch::$dispatch.kind()),+
                }
            }

            const fn constant_expression_support(self) -> BuiltinConstantExpressionSupport {
                match self {
                    $(Self::$variant => BuiltinConstantExpressionSupport::$constant_expression),+
                }
            }

            pub(crate) const fn option_constant_expression_support(
                self,
            ) -> OptionConstantExpressionSupport {
                self.constant_expression_support().option()
            }

            pub(crate) fn script_evaluation(self, args: &[crate::resolved::Expr]) -> ScriptEvaluation {
                let evaluation = match self {
                    $(Self::$variant => ScriptEvaluation::$script_evaluation),+
                };
                if self == Self::RangeBucket && !args.first().is_some_and(|arg| matches!(
                    arg.ty(),
                    crate::Type::Int32 | crate::Type::Int64
                        | crate::Type::Uint32 | crate::Type::Uint64
                        | crate::Type::Float32 | crate::Type::Float64
                        | crate::Type::Bool | crate::Type::String | crate::Type::Bytes
                        | crate::Type::Numeric | crate::Type::BigNumeric
                        | crate::Type::Date | crate::Type::Datetime
                        | crate::Type::Time | crate::Type::Timestamp
                )) {
                    ScriptEvaluation::Deferred
                } else {
                    evaluation
                }
            }

            pub(crate) const fn allowed_in_column_default(self) -> bool {
                self.constant_expression_support().allowed_in_column_default()
            }

            pub(in crate::analyzer) const fn dispatch(self) -> Dispatch {
                match self {
                    $(Self::$variant => Dispatch::$dispatch),+
                }
            }

            pub(super) const fn signatures(self) -> &'static [Signature] {
                match self {
                    $($(Self::$variant => $signatures,)?)+
                    _ => &[],
                }
            }

            pub(super) const fn report_signatures(self) -> &'static [Signature] {
                match self {
                    $($(Self::$variant => $report_signatures,)?)+
                    _ => &[],
                }
            }

            pub(super) const fn sql(self) -> Sql {
                match self {
                    $($(Self::$variant => $sql,)?)+
                    _ => CALL,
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
                match self {
                    $($(Self::$variant => Some($window),)?)+
                    _ => None,
                }
            }

            pub(super) const fn arguments_are_coercible(self) -> bool {
                match self {
                    $($(Self::$variant => $coercible,)?)+
                    _ => true,
                }
            }

            pub(in crate::analyzer) const fn supports_distinct_modifier(self) -> bool {
                match self {
                    $($(Self::$variant => $distinct,)?)+
                    _ => true,
                }
            }

            /// Whether `DISTINCT` is refused for this aggregate by its name alone,
            /// before its argument types are checked.
            pub const fn refuses_distinct_by_name(self) -> bool {
                match self {
                    $($(Self::$variant => $refuses_distinct_by_name,)?)+
                    _ => false,
                }
            }

            /// Whether the aggregate, inside `MATCH_RECOGNIZE`, orders its input by
            /// match row number, as `FIRST` and `LAST` do.
            pub const fn orders_by_match_row_number(self) -> bool {
                match self {
                    $($(Self::$variant => $match_row_number_order,)?)+
                    _ => false,
                }
            }

            pub(in crate::analyzer) const fn special_argument_family(
                self,
            ) -> Option<SpecialArgumentFamily> {
                match self {
                    $($(Self::$variant => Some($special_args),)?)+
                    _ => None,
                }
            }

            /// Whether the aggregate accepts `ORDER BY` and `LIMIT` inside its
            /// argument list, as `ARRAY_AGG` and `STRING_AGG` do.
            pub const fn supports_order_by_arguments(self) -> bool {
                match self {
                    $($(Self::$variant => $order_by_arguments,)?)+
                    _ => false,
                }
            }

            pub(in crate::analyzer) const fn supports_having_modifier(self) -> bool {
                match self {
                    $($(Self::$variant => $having_modifier,)?)+
                    _ => true,
                }
            }

            pub(in crate::analyzer) const fn supports_where_modifier(self) -> bool {
                match self {
                    $($(Self::$variant => $where_modifier,)?)+
                    _ => true,
                }
            }

            pub(in crate::analyzer) const fn supports_group_by_modifier(self) -> bool {
                match self {
                    $($(Self::$variant => $group_by_modifier,)?)+
                    _ => true,
                }
            }

            pub(super) const fn pre_resolution(self) -> Option<ArgumentCheck> {
                match self {
                    $($(Self::$variant => Some($pre),)?)+
                    _ => None,
                }
            }

            pub(super) const fn post_resolution(self) -> Option<ArgumentCheck> {
                match self {
                    $($(Self::$variant => Some($post),)?)+
                    _ => None,
                }
            }

            pub(super) const fn final_argument_check(self) -> Option<ArgumentCheck> {
                match self {
                    $($(Self::$variant => Some($final_check),)?)+
                    _ => None,
                }
            }

            pub(crate) const fn safe_error_uses_qualified_name(self) -> bool {
                match self {
                    $($(Self::$variant => $safe_qualified_name,)?)+
                    _ => false,
                }
            }

            pub(crate) const fn aliases(self) -> &'static [&'static str] {
                match self {
                    $($(Self::$variant => &[$($alias),*],)?)+
                    _ => &[],
                }
            }

            pub(crate) fn written_alias(self, written: &str) -> crate::resolved::WrittenAlias {
                let written = ascii::lower(written);
                let aliases = self.aliases();
                assert!(
                    aliases.len() <= usize::from(u8::MAX),
                    "`{}` has more registered aliases than `WrittenAlias::Alias` can index; \
                     that field is one byte so that carrying it does not grow `resolved::Expr` \
                     past the budget `benches/sizes.rs` pins",
                    self.name()
                );
                aliases
                    .iter()
                    .position(|alias| *alias == written.as_str())
                    .map_or(crate::resolved::WrittenAlias::Canonical, |at| {
                        crate::resolved::WrittenAlias::Alias(at as u8)
                    })
            }

            pub(super) const fn safe_error_mode(self) -> SafeErrorMode {
                match self {
                    $(Self::$variant => SafeErrorMode::$safe,)+
                }
            }

            /// Whether BigQuery accepts the function with a `SAFE.` prefix.
            pub const fn bigquery_allows_safe_prefix(self) -> bool {
                matches!(self.safe_error_mode(), SafeErrorMode::BigQueryAllows)
            }

            pub(super) const fn collation_use(self) -> CollationUse {
                match self {
                    $($(Self::$variant => CollationUse::$collation,)?)+
                    _ => CollationUse::Propagates,
                }
            }

            pub(super) const fn collation_propagation(self) -> CollationPropagation {
                match self {
                    $($(Self::$variant => CollationPropagation::$collation_propagation,)?)+
                    _ => CollationPropagation::EveryArgument,
                }
            }

            pub(super) const fn wraps_array_result(self) -> bool {
                match self {
                    $($(Self::$variant => $wraps,)?)+
                    _ => false,
                }
            }

            pub(super) const fn array_element_arguments(self) -> &'static [usize] {
                match self {
                    $($(Self::$variant => $elements,)?)+
                    _ => &[],
                }
            }

            pub(in crate::analyzer) const fn is_graph_scalar(self) -> bool {
                match self {
                    $($(Self::$variant => $graph,)?)+
                    _ => false,
                }
            }

            pub(super) const fn is_suggestible(self) -> bool {
                match self {
                    $($(Self::$variant => $suggestible,)?)+
                    _ => !self.is_internal(),
                }
            }

            /// Whether the function can return a different result for the same
            /// arguments, such as `RAND` or `CURRENT_TIMESTAMP`.
            pub const fn is_volatile(self) -> bool {
                match self {
                    $($(Self::$variant => $volatile,)?)+
                    _ => false,
                }
            }

            fn by_name(name: &str) -> Option<Self> {
                let at = Self::BY_NAME
                    .binary_search_by(|function| function.name().cmp(name))
                    .ok()?;
                Some(Self::BY_NAME[at])
            }

            fn by_alias(name: &str) -> Option<Self> {
                match name {
                    $($($($alias => Some(Self::$variant),)*)?)+
                    _ => None,
                }
            }

            fn by_name_or_alias(name: &str) -> Option<Self> {
                Self::by_name(name).or_else(|| Self::by_alias(name))
            }
        }
    };
}

builtin_functions! {
    Abs => "abs" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int32)] -> Int32),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Uint32)] -> Uint32),
            sig!([req!(Uint64)] -> Uint64),
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric),
        ],
    },
    Acos => "acos" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Acosh => "acosh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Agg => "agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: NonScalar,
        distinct: false,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: &[sig!([req!(MeasureAny1)] -> Any1)],
    },
    AllDifferent => "all_different" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, suggestible: false, },
    AnyValue => "any_value" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: ANY_TO_SAME_TYPE,
    },
    ApproxCountDistinct => "approx_count_distinct" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        collation: Operates,
        signatures: &[
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING)] -> Int64),
        ],
    },
    ApproxQuantiles => "approx_quantiles" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { null_handling: true, ..AGGREGATE_WINDOW },
        collation: Rejects,
        signatures: &[
            sig!([constrained(req!(Any1), &COMPARABLE),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> ArrayAny1),
        ],
    },
    ApproxTopCount => "approx_top_count" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        collation: Rejects,
        signatures: &[
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopCountStruct),
        ],
    },
    ApproxTopSum => "approx_top_sum" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        collation: Rejects,
        signatures: &[
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING), req!(Int64),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopSumStruct),
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING), req!(Uint64),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopSumStruct),
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING), req!(Float64),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopSumStruct),
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING), req!(Numeric),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopSumStruct, Numeric),
            sig!([constrained(req!(Any1), &SUPPORTS_GROUPING), req!(BigNumeric),
                  constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> TopSumStruct, BigNumeric),
        ],
    },
    ArrayAgg => "array_agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { null_handling: true, ..AGGREGATE_WINDOW },
        order_by_arguments: true,
        pre: ArgumentCheck::ArrayAgg,
        wraps_array_result: true,
        signatures: &[
            sig!([req!(Any1)] -> ArrayAny1),
        ],
    },
    ArrayConcat => "array_concat" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::ArrayConcat,
        signatures: &[
            sig!([req!(ArrayAny1), rep!(ArrayAny1)] -> ArrayAny1),
        ],
    },
    ArrayConcatAgg => "array_concat_agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        order_by_arguments: true,
        pre: ArgumentCheck::ArrayConcat,
        signatures: ARRAY_TO_SAME_ARRAY,
    },
    ArrayFirst => "array_first" = Scalar {
        constant_expression: OptionRequestStatementOrClause,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        array_element_arguments: &[0],
        signatures: INPUT_ARRAY_TO_ELEMENT,
    },
    ArrayFirstN => "array_first_n" = Scalar {
        constant_expression: OptionRequestStatementOrClause,
        safe: BigQueryRefuses, script_evaluation: Deferred, wraps_array_result: true,
        signatures: &[sig!([req!(ArrayAny1), req!(Int64)] -> ArrayAny1)],
    },
    ArrayIncludes => "array_includes" = Scalar {
        constant_expression: OptionRequestStatementOrClause,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        post: ArgumentCheck::ArrayElementEquality,
        collation: Operates,
        array_element_arguments: &[0],
        signatures: &[
            sig!([
                pos_named!(ArrayAny1, "array_to_search"),
                pos_named!(Any1, "search_value")
            ] -> Bool),
            sig!([
                pos_named!(ArrayAny1, "array_to_search"),
                pos_named!(LambdaAny1ToBool, "condition")
            ] -> Bool),
        ],
    },
    ArrayIncludesAll => "array_includes_all" = Scalar {
        constant_expression: OptionRefusedOrRequestStatementOrClause,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        post: ArgumentCheck::ArrayElementEquality,
        collation: Operates,
        array_element_arguments: &[0, 1],
        signatures: ARRAY_SEARCH_PAIR_TO_BOOL,
    },
    ArrayIncludesAny => "array_includes_any" = Scalar {
        constant_expression: OptionRefusedOrRequestStatementOrClause,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        post: ArgumentCheck::ArrayElementEquality,
        collation: Operates,
        array_element_arguments: &[0, 1],
        signatures: ARRAY_SEARCH_PAIR_TO_BOOL,
    },
    ArrayIsDistinct => "array_is_distinct" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::ArrayIsDistinct,
        signatures: &[
            sig!([req!(ArrayAny1)] -> Bool),
        ],
    },
    ArrayLast => "array_last" = Scalar {
        constant_expression: OptionRequestStatementOrClause,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        array_element_arguments: &[0],
        signatures: INPUT_ARRAY_TO_ELEMENT,
    },
    ArrayLength => "array_length" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(ArrayAny1)] -> Int64),
        ],
    },
    ArrayReverse => "array_reverse" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: ARRAY_TO_SAME_ARRAY,
    },
    ArraySlice => "array_slice" = Scalar {
        constant_expression: OptionRequestStatementOrClause,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([
                pos_named!(ArrayAny1, "array_to_slice"),
                pos_named!(Int64, "start_offset"),
                pos_named!(Int64, "end_offset")
            ] -> ArrayAny1),
        ],
    },
    ArrayToString => "array_to_string" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        array_element_arguments: &[0],
        signatures: &[
            sig!([req!(ArrayString), req!(String), opt!(String)] -> String),
            sig!([req!(ArrayBytes), req!(Bytes), opt!(Bytes)] -> Bytes),
        ],
    },
    ArrayTransform => "array_transform" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        signatures: &[sig!([req!(ArrayAny1), req!(LambdaAny1ToAny2)] -> ArrayAny2)],
    },
    Ascii => "ascii" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: TEXT_TO_INT64,
    },
    Asin => "asin" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Asinh => "asinh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Atan => "atan" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Atan2 => "atan2" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Float64), req!(Float64)] -> Float64),
        ],
    },
    Atanh => "atanh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Avg => "avg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(Int64)] -> Float64),
            sig!([req!(Uint64)] -> Float64),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Interval)] -> Interval),
        ],
    },
    BagOfWords => "bag_of_words" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:BAG_OF_WORDS"), ..CALL },
        wraps_array_result: true,
        signatures: &[sig!([req!(ArrayString)] -> ArrayTermCount)],
    },
    BitAnd => "bit_and" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BITWISE_AGGREGATE,
    },
    BitCount => "bit_count" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int32)] -> Int64),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Uint64)] -> Int64),
            sig!([req!(Bytes)] -> Int64),
        ],
    },
    BitOr => "bit_or" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BITWISE_AGGREGATE,
    },
    BitXor => "bit_xor" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BITWISE_AGGREGATE,
    },
    Bool => "bool" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: JSON_TO_BOOL,
    },
    ByteLength => "byte_length" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        aliases: &["octet_length"],
        signatures: TEXT_TO_INT64,
    },
    Cbrt => "cbrt" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DECIMAL_UNARY, },
    Ceil => "ceil" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, aliases: &["ceiling"], signatures: CEIL_FLOOR, },
    CharLength => "char_length" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        aliases: &["character_length"],
        signatures: STRING_TO_INT64,
    },
    Chr => "chr" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64)] -> String),
        ],
    },
    Classifier => "classifier" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    Coalesce => "coalesce" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: SAME_TYPE_VARARGS,
    },
    CodePointsToBytes => "code_points_to_bytes" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(ArrayInt64)] -> Bytes),
        ],
    },
    CodePointsToString => "code_points_to_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(ArrayInt64)] -> String),
        ],
    },
    Collate => "collate" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::Collate,
        collation_propagation: NoArgument,
        suggestible: false,
        signatures: &[
            sig!([req!(String), req!(String)] -> String),
        ],
    },
    Concat => "concat" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([concat_coercible(req!(String)), concat_coercible(rep!(String))] -> String),
            sig!([req!(Bytes), rep!(Bytes)] -> Bytes),
        ],
    },
    ContainsSubstr => "contains_substr" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql {
            name: Some("DREMELGOOGLESQL:CONTAINS_SUBSTR"),
            ..CALL
        },
        signatures: &[sig!([
            req!(Arbitrary),
            req!(String),
            named_opt!(String, "json_scope" = "JSON_VALUES")
        ] -> Bool)],
    },
    Corr => "corr" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        refuses_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    Cos => "cos" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Cosh => "cosh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    CosineDistance => "cosine_distance" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: VECTOR_DISTANCE,
    },
    Cot => "cot" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Coth => "coth" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Count => "count" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: ANY_TO_INT64,
    },
    Countif => "countif" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(Bool)] -> Int64),
        ],
    },
    CovarPop => "covar_pop" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        refuses_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    CovarSamp => "covar_samp" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        refuses_distinct_by_name: true,
        signatures: BIVARIATE_STATISTIC,
    },
    Csc => "csc" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Csch => "csch" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    CumeDist => "cume_dist" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: NO_ARGS_TO_FLOAT64,
    },
    CurrentDate => "current_date" = Scalar {
        constant_expression: NoOptionRefusalAndColumnDefault,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([opt!(String)] -> Date),
        ],
    },
    CurrentDatetime => "current_datetime" = Scalar {
        constant_expression: NoOptionRefusalAndColumnDefault,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([opt!(String)] -> Datetime),
        ],
    },
    CurrentTime => "current_time" = Scalar {
        constant_expression: NoOptionRefusalAndColumnDefault,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([opt!(String)] -> Time),
        ],
    },
    CurrentTimestamp => "current_timestamp" = Scalar {
        constant_expression: NoOptionRefusalAndColumnDefault,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([] -> Timestamp)],
    },
    Date => "date" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Timestamp), opt!(String)] -> Date),
            sig!([req!(Datetime)] -> Date),
            sig!([req!(Int64), req!(Int64), req!(Int64)] -> Date),
            sig!([req!(Date)] -> Date, NoStringLiterals),
            sig!([req!(String)] -> Date, NoStringLiterals),
        ],
    },
    DateAdd => "date_add" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_DATE_FIRST,
    },
    DateBucket => "date_bucket" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: TEMPORAL_BUCKET_DATE_FIRST,
    },
    DateDiff => "date_diff" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartDiff,
        special_args: SpecialArgumentFamily::DateDiff,
        signatures: &[
            sig!([req!(Date), req!(Date), req!(DatePart)] -> Int64),
            sig!([req!(Datetime), req!(Datetime), req!(DatePart)] -> Int64, NoLiteralOrParameterStringAtFirstOrSecond),
            sig!([req!(Timestamp), req!(Timestamp), req!(DatePart)] -> Int64, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    DateFromUnixDate => "date_from_unix_date" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64)] -> Date),
        ],
    },
    DateSub => "date_sub" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_DATE_FIRST,
    },
    DateTrunc => "date_trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartTrunc,
        special_args: SpecialArgumentFamily::DateTrunc,
        signatures: &[
            sig!([req!(Date), req!(DatePart)] -> Date),
            sig!([req!(Datetime), req!(DatePart)] -> Datetime, NoLiteralOrParameterStringAtFirstOrSecond),
            sig!([req!(Timestamp), req!(DatePart), opt!(String)] -> Timestamp, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    Datetime => "datetime" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64), req!(Int64), req!(Int64), req!(Int64), req!(Int64), req!(Int64)] -> Datetime),
            sig!([req!(Date), req!(Time)] -> Datetime),
            sig!([req!(Timestamp), opt!(String)] -> Datetime),
            sig!([req!(Date)] -> Datetime),
            sig!([req!(Datetime)] -> Datetime),
            sig!([req!(String)] -> Datetime),
        ],
    },
    DatetimeAdd => "datetime_add" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_DATETIME_FIRST,
    },
    DatetimeBucket => "datetime_bucket" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: TEMPORAL_BUCKET_DATETIME_FIRST,
    },
    DatetimeDiff => "datetime_diff" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        post: ArgumentCheck::DatePartDiff,
        special_args: SpecialArgumentFamily::DateDiff,
        signatures: &[
            sig!([req!(Datetime), req!(Datetime), req!(DatePart)] -> Int64),
            sig!([req!(Timestamp), req!(Timestamp), req!(DatePart)] -> Int64, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    DatetimeSub => "datetime_sub" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_DATETIME_FIRST,
    },
    DatetimeTrunc => "datetime_trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartTrunc,
        special_args: SpecialArgumentFamily::DateTrunc,
        signatures: &[
            sig!([req!(Datetime), req!(DatePart)] -> Datetime),
            sig!([req!(Timestamp), req!(DatePart), opt!(String)] -> Timestamp, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    DenseRank => "dense_rank" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: NO_ARGS_TO_INT64,
    },
    DestinationNodeId => "destination_node_id" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: NonScalar,
        graph_scalar: true,
        suggestible: false,
    },
    DeterministicDecryptBytes => "deterministic_decrypt_bytes" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: DECRYPT_BYTES,
    },
    DeterministicDecryptString => "deterministic_decrypt_string" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: DECRYPT_STRING,
    },
    DeterministicEncrypt => "deterministic_encrypt" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: ENCRYPT,
    },
    Div => "div" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DIV_MOD, },
    DlpDeterministicDecrypt => "dlp_deterministic_decrypt" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_DECRYPT"), ..CALL },
        signatures: DLP_CRYPT,
    },
    DlpDeterministicEncrypt => "dlp_deterministic_encrypt" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_ENCRYPT"), ..CALL },
        signatures: DLP_CRYPT,
    },
    DlpKeyChain => "dlp_key_chain" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:DLP_KEY_CHAIN"), ..CALL },
        signatures: &[sig!([constrained(req!(String), &NON_NULL_NON_AGGREGATE), constrained(req!(Bytes), &NON_NULL_NON_AGGREGATE)] -> StructDlpKeyChain)],
    },
    Edges => "edges" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    EditDistance => "edit_distance" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(String), req!(String), named_opt!(Int64, "max_distance")] -> Int64),
            sig!([req!(Bytes), req!(Bytes), named_opt!(Int64, "max_distance")] -> Int64),
        ],
    },
    ElementDefinitionName => "element_definition_name" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        graph_scalar: true,
        suggestible: false,
    },
    ElementId => "element_id" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    ElementwiseAvg => "elementwise_avg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(ArrayInt64)] -> ArrayFloat64),
            sig!([req!(ArrayFloat64)] -> ArrayFloat64),
            sig!([req!(ArrayNumeric)] -> ArrayNumeric),
            sig!([req!(ArrayBigNumeric)] -> ArrayBigNumeric),
            sig!([req!(ArrayInterval)] -> ArrayInterval),
        ],
    },
    ElementwiseSum => "elementwise_sum" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(ArrayInt64)] -> ArrayInt64),
            sig!([req!(ArrayFloat64)] -> ArrayFloat64),
            sig!([req!(ArrayNumeric)] -> ArrayNumeric),
            sig!([req!(ArrayBigNumeric)] -> ArrayBigNumeric),
            sig!([req!(ArrayInterval)] -> ArrayInterval),
        ],
    },
    EndsWith => "ends_with" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation: Operates,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    Error => "error" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: STRING_TO_INT64,
    },
    EuclideanDistance => "euclidean_distance" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: VECTOR_DISTANCE,
    },
    Exp => "exp" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DECIMAL_UNARY, },
    FarmFingerprint => "farm_fingerprint" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Bytes)] -> Int64), sig!([req!(String)] -> Int64)],
    },
    First => "first" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: NonScalar,
        distinct: false,
        match_row_number_order: true,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: ANY_TO_SAME_TYPE,
    },
    FirstValue => "first_value" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: true, null_handling: true },
        signatures: NON_NULL_ANY_TO_SAME_TYPE,
    },
    Flatten => "flatten" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    Float64 => "float64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                named_opt!(String, "wide_number_mode" = "round"),
            ] -> Float64),
        ],
    },
    Floor => "floor" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: CEIL_FLOOR, },
    Format => "format" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        post: ArgumentCheck::Format,
        collation_propagation: FirstArgument,
        signatures: &[
            sig!([req!(String), rep!(Arbitrary)] -> String),
        ],
    },
    FormatDate => "format_date" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(Date)] -> String),
            sig!([req!(String), req!(Datetime)] -> String, NoLiteralOrParameterStringAtSecond),
            sig!([req!(String), req!(Timestamp), opt!(String)] -> String, NoLiteralOrParameterStringAtSecond),
        ],
    },
    FormatDatetime => "format_datetime" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(Datetime)] -> String),
            sig!([req!(String), req!(Timestamp), opt!(String)] -> String, NoLiteralOrParameterStringAtSecond),
        ],
    },
    FormatTime => "format_time" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(Time)] -> String),
        ],
    },
    FormatTimestamp => "format_timestamp" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(Timestamp), opt!(String)] -> String),
            sig!([req!(String), req!(Datetime)] -> String, NoLiteralOrParameterStringAtSecond),
        ],
    },
    FpeDecrypt => "fpe_decrypt" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Deferred, wraps_array_result: true, signatures: FPE,
    },
    FpeEncrypt => "fpe_encrypt" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Deferred, wraps_array_result: true, signatures: FPE,
    },
    FromBase32 => "from_base32" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: STRING_TO_BYTES,
    },
    FromBase64 => "from_base64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: STRING_TO_BYTES,
    },
    FromHex => "from_hex" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: STRING_TO_BYTES,
    },
    GenerateArray => "generate_array" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Int64), req!(Int64), opt!(Int64)] -> ArrayInt64),
            sig!([req!(Uint64), req!(Uint64), opt!(Uint64)] -> ArrayUint64),
            sig!([req!(Numeric), req!(Numeric), opt!(Numeric)] -> ArrayNumeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric), opt!(BigNumeric)] -> ArrayBigNumeric, BigNumeric),
            sig!([req!(Float64), req!(Float64), opt!(Float64)] -> ArrayFloat64),
        ],
    },
    GenerateDateArray => "generate_date_array" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { render: Render::GenerateChronoArray, ..CALL },
        pre: ArgumentCheck::GenerateDateArray,
        special_args: SpecialArgumentFamily::GenerateChronoArray,
        signatures: &[
            sig!([req!(Date), req!(Date), opt!(Int64), opt!(DatePart)] -> ArrayDate),
        ],
    },
    GenerateRangeArray => "generate_range_array" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0]),
        signatures: &[
            sig!([req!(RangeTimestamp), req!(Interval), opt!(Bool)] -> ArrayRangeTimestamp),
            sig!([req!(RangeDate), req!(Interval), opt!(Bool)] -> ArrayRangeDate),
            sig!([req!(RangeDatetime), req!(Interval), opt!(Bool)] -> ArrayRangeDatetime),
        ],
    },
    GenerateTimestampArray => "generate_timestamp_array" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { render: Render::GenerateChronoArray, ..CALL },
        pre: ArgumentCheck::GenerateTimestampArray,
        special_args: SpecialArgumentFamily::GenerateChronoArray,
        signatures: &[
            sig!([req!(Timestamp), req!(Timestamp), req!(Int64), req!(DatePart)] -> ArrayTimestamp),
        ],
    },
    GenerateUuid => "generate_uuid" = Scalar {
        constant_expression: OptionRefusedAndColumnDefault,
        safe: BigQueryRefuses, script_evaluation: Fold,
        volatile: true,
        signatures: NO_ARGS_TO_STRING,
    },
    Greatest => "greatest" = Scalar {
        constant_expression: OptionRefusedWhenCollated,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::GreatestLeast,
        collation: Operates,
        signatures: SAME_TYPE_VARARGS,
    },
    Grouping => "grouping" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: NonScalar,
        distinct: false,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        post: ArgumentCheck::Grouping("Grouping"),
        signatures: ANY_TO_INT64,
    },
    IeeeDivide => "ieee_divide" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Float64), req!(Float64)] -> Float64),
            sig!([req!(Float32), req!(Float32)] -> Float32),
        ],
    },
    If => "if" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Bool), req!(Any1), req!(Any1)] -> Any1),
        ],
    },
    Ifnull => "ifnull" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: SAME_TYPE_PAIR,
    },
    Initcap => "initcap" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: &[
            sig!([req!(String), opt!(String)] -> String),
        ],
    },
    Instr => "instr" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Operates,
        signatures: &[
            sig!([req!(String), req!(String), opt!(Int64), opt!(Int64)] -> Int64),
            sig!([req!(Bytes), req!(Bytes), opt!(Int64), opt!(Int64)] -> Int64),
        ],
    },
    Int64 => "int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: JSON_TO_INT64,
    },
    IsAcyclic => "is_acyclic" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    IsFirst => "is_first" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Optional, framing: false, null_handling: false },
        signatures: LITERAL_OR_PARAMETER_INT64_TO_BOOL,
    },
    IsInf => "is_inf" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: FLOAT64_TO_BOOL,
    },
    IsLast => "is_last" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Optional, framing: false, null_handling: false },
        signatures: LITERAL_OR_PARAMETER_INT64_TO_BOOL,
    },
    IsNan => "is_nan" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: FLOAT64_TO_BOOL,
    },
    IsSimple => "is_simple" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    IsTrail => "is_trail" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    JsonArray => "json_array" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: &[
            sig!([rep!(Arbitrary)] -> Json),
        ],
    },
    JsonArrayAppend => "json_array_append" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION),
                req!(Arbitrary),
                constrained(rep!(String), &MUST_BE_CONSTANT_EXPRESSION),
                rep!(Arbitrary),
                constrained(named_opt!(Bool, "append_each_element"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Json),
        ],
    },
    JsonArrayInsert => "json_array_insert" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION),
                req!(Arbitrary),
                constrained(rep!(String), &MUST_BE_CONSTANT_EXPRESSION),
                rep!(Arbitrary),
                constrained(named_opt!(Bool, "insert_each_element"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Json),
        ],
    },
    JsonExtract => "json_extract" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE,
    },
    JsonExtractArray => "json_extract_array" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE_ARRAY,
    },
    JsonExtractScalar => "json_extract_scalar" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING,
    },
    JsonExtractStringArray => "json_extract_string_array" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING_ARRAY,
    },
    JsonFlatten => "json_flatten" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Deferred,
        suggestible: false,
        signatures: &[
            sig!([req!(Json)] -> ArrayJson),
        ],
    },
    JsonKeys => "json_keys" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                opt!(Int64 = i64::MAX),
                constrained(named_opt!(String, "mode" = "strict"), &MUST_BE_CONSTANT_EXPRESSION),
            ] -> ArrayString),
        ],
    },
    JsonObject => "json_object" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: &[
            sig!([rep!(String), rep!(Arbitrary)] -> Json),
            sig!([req!(ArrayString), req!(ArrayAny1)] -> Json),
        ],
    },
    JsonQuery => "json_query" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE,
    },
    JsonQueryArray => "json_query_array" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_SAME_TYPE_ARRAY,
    },
    JsonRemove => "json_remove" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION),
                constrained(rep!(String), &MUST_BE_CONSTANT_EXPRESSION),
            ] -> Json),
        ],
    },
    JsonSet => "json_set" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Json),
                constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION),
                req!(Arbitrary),
                constrained(rep!(String), &MUST_BE_CONSTANT_EXPRESSION),
                rep!(Arbitrary),
                constrained(named_opt!(Bool, "create_if_missing"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Json),
        ],
    },
    JsonStripNulls => "json_strip_nulls" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: &[
            sig!([
                req!(Json),
                constrained(opt!(String = "$"), &MUST_BE_CONSTANT_EXPRESSION),
                constrained(named_opt!(Bool, "include_arrays" = true), &JSON_STRIP_NULLS_FLAG),
                constrained(named_opt!(Bool, "remove_empty" = false), &JSON_STRIP_NULLS_FLAG),
            ] -> Json),
        ],
    },
    JsonType => "json_type" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: JSON_TO_STRING,
    },
    JsonValue => "json_value" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING,
    },
    JsonValueArray => "json_value_array" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: JSON_PATH_TO_STRING_ARRAY,
    },
    JustifyDays => "justify_days" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: INTERVAL_TO_INTERVAL,
    },
    JustifyHours => "justify_hours" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: INTERVAL_TO_INTERVAL,
    },
    JustifyInterval => "justify_interval" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: INTERVAL_TO_INTERVAL,
    },
    Labels => "labels" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    Lag => "lag" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: OFFSET_WITH_DEFAULT,
    },
    Last => "last" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: NonScalar,
        distinct: false,
        match_row_number_order: true,
        having_modifier: false,
        where_modifier: false,
        group_by_modifier: false,
        signatures: ANY_TO_SAME_TYPE,
    },
    LastDay => "last_day" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartLastDay,
        special_args: SpecialArgumentFamily::DateTrunc,
        signatures: &[
            sig!([req!(Date), opt!(DatePart)] -> Date),
            sig!([req!(Datetime), opt!(DatePart)] -> Date),
        ],
    },
    LastValue => "last_value" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: true, null_handling: true },
        signatures: NON_NULL_ANY_TO_SAME_TYPE,
    },
    LaxBool => "lax_bool" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        suggestible: false,
        signatures: JSON_TO_BOOL,
    },
    LaxFloat64 => "lax_float64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Json)] -> Float64),
        ],
    },
    LaxInt64 => "lax_int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        suggestible: false,
        signatures: JSON_TO_INT64,
    },
    LaxString => "lax_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        suggestible: false,
        signatures: JSON_TO_STRING,
    },
    Lead => "lead" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: OFFSET_WITH_DEFAULT,
    },
    Least => "least" = Scalar {
        constant_expression: OptionRefusedWhenCollated,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::GreatestLeast,
        collation: Operates,
        signatures: SAME_TYPE_VARARGS,
    },
    Left => "left" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: VALUE_AND_COUNT, },
    Length => "length" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TEXT_TO_INT64,
    },
    Ln => "ln" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DECIMAL_UNARY, },
    Log => "log" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Float64), opt!(Float64)] -> Float64),
            sig!([req!(Numeric), opt!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), opt!(BigNumeric)] -> BigNumeric, BigNumeric),
        ],
    },
    Log10 => "log10" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DECIMAL_UNARY, },
    LogicalAnd => "logical_and" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BOOL_TO_BOOL,
    },
    LogicalOr => "logical_or" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BOOL_TO_BOOL,
    },
    Lower => "lower" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TEXT_TO_SAME_TYPE,
    },
    Lpad => "lpad" = Scalar { constant_expression: OptionRefused, safe: BigQueryAllows, script_evaluation: Deferred, signatures: PAD, },
    Ltrim => "ltrim" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: TRIM_LIKE, },
    MakeInterval => "make_interval" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([
            pos_or_named!(Int64, "year" = 0),
            pos_or_named!(Int64, "month" = 0),
            pos_or_named!(Int64, "day" = 0),
            pos_or_named!(Int64, "hour" = 0),
            pos_or_named!(Int64, "minute" = 0),
            pos_or_named!(Int64, "second" = 0)
        ] -> Interval)],
    },
    MatchNumber => "match_number" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    MatchRowNumber => "match_row_number" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    Max => "max" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        pre: ArgumentCheck::Ordering("MAX"),
        collation: Operates,
        signatures: ANY_TO_SAME_TYPE,
    },
    MaxBy => "max_by" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        sql: Sql { name: Some("bigquerygooglesql:max_by"), ..CALL },
        distinct: false,
        having_modifier: false,
        signatures: BY_EXTREME,
    },
    Md5 => "md5" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryRefuses, script_evaluation: Fold, signatures: DIGEST, },
    Min => "min" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        pre: ArgumentCheck::Ordering("MIN"),
        collation: Operates,
        signatures: ANY_TO_SAME_TYPE,
    },
    MinBy => "min_by" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        sql: Sql { name: Some("bigquerygooglesql:min_by"), ..CALL },
        distinct: false,
        having_modifier: false,
        signatures: BY_EXTREME,
    },
    Mod => "mod" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DIV_MOD, },
    Next => "next" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    Nodes => "nodes" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    Normalize => "normalize" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        special_args: SpecialArgumentFamily::StringNormalize,
        signatures: STRING_WITH_NORMALIZE_MODE,
    },
    NormalizeAndCasefold => "normalize_and_casefold" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        special_args: SpecialArgumentFamily::StringNormalize,
        signatures: STRING_WITH_NORMALIZE_MODE,
    },
    NthValue => "nth_value" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: true, null_handling: true },
        signatures: &[
            sig!([req!(Any1), constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> Any1),
        ],
    },
    Ntile => "ntile" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: &[
            sig!([constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> Int64),
        ],
    },
    Nullif => "nullif" = Scalar {
        constant_expression: OptionRefusedWhenCollated,
        safe: BigQueryRefuses, script_evaluation: Fold,
        post: ArgumentCheck::Equality("NULLIF"),
        collation: Operates,
        signatures: SAME_TYPE_PAIR,
    },
    ParseBignumeric => "parse_bignumeric" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String)] -> BigNumeric),
        ],
    },
    ParseDate => "parse_date" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(String)] -> Date),
        ],
    },
    ParseDatetime => "parse_datetime" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(String)] -> Datetime),
        ],
    },
    ParseJson => "parse_json" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(String),
                named_opt!(String, "wide_number_mode" = "exact"),
            ] -> Json),
        ],
    },
    ParseNumeric => "parse_numeric" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String)] -> Numeric),
        ],
    },
    ParseTime => "parse_time" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(String)] -> Time),
        ],
    },
    ParseTimestamp => "parse_timestamp" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), req!(String), opt!(String)] -> Timestamp),
        ],
    },
    Path => "path" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, suggestible: false, },
    PathFirst => "path_first" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    PathLast => "path_last" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    PathLength => "path_length" = Scalar { constant_expression: NoOptionRefusal, safe: ResolverRefuses, script_evaluation: Unsupported, graph_scalar: true, suggestible: false, },
    PercentRank => "percent_rank" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: NO_ARGS_TO_FLOAT64,
    },
    PercentileCont => "percentile_cont" = AggregateOverOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: true },
        distinct: false,
        signatures: &[
            sig!([req!(Float64), constrained(req!(Float64), &PERCENTILE)] -> Float64),
            sig!([req!(Numeric), constrained(req!(Numeric), &PERCENTILE)]
                -> Numeric, AllArgumentsNumericOrBigNumeric),
            sig!([req!(BigNumeric), constrained(req!(BigNumeric), &PERCENTILE)]
                -> BigNumeric, AllArgumentsNumericOrBigNumeric),
        ],
    },
    PercentileDisc => "percentile_disc" = AggregateOverOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: true },
        distinct: false,
        collation: Operates,
        signatures: &[
            sig!([constrained(req!(Any1), &COMPARABLE),
                  constrained(req!(Float64), &PERCENTILE)] -> Any1),
            sig!([constrained(req!(Any1), &COMPARABLE),
                  constrained(req!(Numeric), &PERCENTILE)]
                -> Any1, LastArgumentNumericOrBigNumeric),
            sig!([constrained(req!(Any1), &COMPARABLE),
                  constrained(req!(BigNumeric), &PERCENTILE)]
                -> Any1, LastArgumentNumericOrBigNumeric),
        ],
    },
    Pow => "pow" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        aliases: &["power"],
        signatures: DECIMAL_BINARY,
    },
    Prev => "prev" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    PropertyExists => "property_exists" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        graph_scalar: true,
        suggestible: false,
    },
    PropertyNames => "property_names" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        graph_scalar: true,
        suggestible: false,
    },
    Rand => "rand" = Scalar { constant_expression: OptionRefusedAndColumnDefault, safe: BigQueryRefuses, script_evaluation: Fold, volatile: true, signatures: NO_ARGS_TO_FLOAT64, },
    Range => "range" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::RangeConstructor,
        signatures: &[
            sig!([req!(Date), req!(Date)] -> RangeDate),
            sig!([req!(Datetime), req!(Datetime)] -> RangeDatetime),
            sig!([req!(Timestamp), req!(Timestamp)] -> RangeTimestamp),
        ],
    },
    RangeBucket => "range_bucket" = Scalar {
        constant_expression: OptionRefusedWhenCollated,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::RangeBucket,
        collation: Operates,
        array_element_arguments: &[1],
        signatures: &[
            sig!([req!(Any1), req!(ArrayAny1)] -> Int64),
        ],
    },
    RangeContains => "range_contains" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0]),
        signatures: &[
            sig!([req!(RangeAny1), req!(RangeAny1)] -> Bool),
            sig!([req!(RangeAny1), req!(Any1)] -> Bool),
        ],
    },
    RangeEnd => "range_end" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0]),
        signatures: RANGE_TO_BOUND,
    },
    RangeIntersect => "range_intersect" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0]),
        signatures: &[sig!([req!(RangeAny1), req!(RangeAny1)] -> RangeAny1)],
    },
    RangeOverlaps => "range_overlaps" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0, 1]),
        signatures: &[sig!([req!(RangeAny1), req!(RangeAny1)] -> Bool)],
    },
    RangeStart => "range_start" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        pre: ArgumentCheck::RangeArgumentsMustBeTyped(&[0]),
        signatures: RANGE_TO_BOUND,
    },
    Rank => "rank" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Required, framing: false, null_handling: false },
        signatures: NO_ARGS_TO_INT64,
    },
    RegexpContains => "regexp_contains" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    RegexpExtract => "regexp_extract" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        aliases: &["regexp_substr"],
        signatures: &[
            sig!([req!(String), req!(String), opt!(Int64), opt!(Int64)] -> String),
            sig!([req!(Bytes), req!(Bytes), opt!(Int64), opt!(Int64)] -> Bytes),
        ],
    },
    RegexpExtractAll => "regexp_extract_all" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation: Rejects,
        signatures: &[
            sig!([req!(String), req!(String)] -> ArrayString),
            sig!([req!(Bytes), req!(Bytes)] -> ArrayBytes),
        ],
    },
    RegexpInstr => "regexp_instr" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: &[
            sig!([req!(String), req!(String), opt!(Int64), opt!(Int64), opt!(Int64)] -> Int64),
            sig!([req!(Bytes), req!(Bytes), opt!(Int64), opt!(Int64), opt!(Int64)] -> Int64),
        ],
    },
    RegexpReplace => "regexp_replace" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        collation: Rejects,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Repeat => "repeat" = Scalar { constant_expression: OptionRefused, safe: BigQueryAllows, script_evaluation: Deferred, signatures: VALUE_AND_COUNT, },
    Replace => "replace" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Operates,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Reverse => "reverse" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TEXT_TO_SAME_TYPE,
    },
    Right => "right" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: VALUE_AND_COUNT, },
    Round => "round" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Float32), req!(Int64)] -> Float32),
            sig!([req!(Float64), req!(Int64)] -> Float64),
            sig!([req!(Numeric), req!(Int64)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(Int64)] -> BigNumeric, BigNumeric),
            sig!([req!(Numeric), req!(Int64), req!(RoundingMode)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(Int64), req!(RoundingMode)] -> BigNumeric, BigNumeric),
        ],
    },
    RowNumber => "row_number" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Optional, framing: false, null_handling: false },
        signatures: NO_ARGS_TO_INT64,
    },
    Rpad => "rpad" = Scalar { constant_expression: OptionRefused, safe: BigQueryAllows, script_evaluation: Deferred, signatures: PAD, },
    Rtrim => "rtrim" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: TRIM_LIKE, },
    S2Cellidfrompoint => "s2_cellidfrompoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), pos_or_named!(Int64, "level" = 30)] -> Int64),
        ],
    },
    S2Coveringcellids => "s2_coveringcellids" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), named_opt!(Int64, "min_level" = 0), named_opt!(Int64, "max_level" = 30), named_opt!(Int64, "max_cells" = 8), named_opt!(Float64, "buffer" = 0.0)] -> ArrayInt64),
        ],
    },
    SafeAdd => "safe_add" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: ARITHMETIC_BINARY,
    },
    SafeConvertBytesToString => "safe_convert_bytes_to_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_STRING,
    },
    SafeDivide => "safe_divide" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: DECIMAL_BINARY,
    },
    SafeMultiply => "safe_multiply" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: ARITHMETIC_BINARY,
    },
    SafeNegate => "safe_negate" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        coercible: false,
        signatures: &[
            sig!([req!(Int32)] -> Int32),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
        ],
    },
    SafeSubtract => "safe_subtract" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64), req!(Int64)] -> Int64),
            sig!([req!(Uint64), req!(Uint64)] -> Int64),
            sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Float64), req!(Float64)] -> Float64, FloatingPoint),
        ],
    },
    Same => "same" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, suggestible: false, },
    Search => "search" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:SEARCH"), ..CALL },
        signatures: &[sig!([req!(Arbitrary), constrained(req!(String), &MUST_BE_CONSTANT_EXPRESSION), named_opt!(String, "json_scope"), named_opt!(String, "analyzer"), named_opt!(String, "analyzer_options")] -> Bool)],
    },
    Sec => "sec" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Sech => "sech" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    SessionUser => "session_user" = Scalar { constant_expression: OptionRefusedAndColumnDefault, safe: BigQueryRefuses, script_evaluation: Deferred, signatures: NO_ARGS_TO_STRING, },
    Sha1 => "sha1" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryRefuses, script_evaluation: Fold, signatures: DIGEST, },
    Sha256 => "sha256" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryRefuses, script_evaluation: Fold, signatures: DIGEST, },
    Sha512 => "sha512" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryRefuses, script_evaluation: Fold, signatures: DIGEST, },
    Sign => "sign" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int32)] -> Int32),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Uint32)] -> Uint32),
            sig!([req!(Uint64)] -> Uint64),
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
        ],
    },
    Sin => "sin" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Sinh => "sinh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Soundex => "soundex" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: STRING_TO_STRING,
    },
    SourceNodeId => "source_node_id" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: ResolverRefuses, script_evaluation: Unsupported,
        graph_scalar: true,
        suggestible: false,
    },
    Split => "split" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation: Operates,
        wraps_array_result: true,
        signatures: &[
            sig!([req!(String), opt!(String)] -> ArrayString),
            sig!([req!(Bytes), req!(Bytes)] -> ArrayBytes),
        ],
    },
    Sqrt => "sqrt" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DECIMAL_UNARY, },
    StartsWith => "starts_with" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation: Operates,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    StddevPop => "stddev_pop" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: UNARY_STATISTIC,
    },
    StAngle => "st_angle" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Geography), req!(Geography)] -> Float64),
        ],
    },
    StArea => "st_area" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_MEASURE,
    },
    StAsbinary => "st_asbinary" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography)] -> Bytes),
        ],
    },
    StAsgeojson => "st_asgeojson" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_WITH_PRECISION_TO_STRING,
    },
    StAstext => "st_astext" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_STRING,
    },
    StAzimuth => "st_azimuth" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_FLOAT64,
    },
    StBoundary => "st_boundary" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StBoundingbox => "st_boundingbox" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_BOUNDING_BOX,
    },
    StBuffer => "st_buffer" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Float64), pos_or_named!(Float64, "num_seg_quarter_circle" = 8.0), pos_or_named!(Bool, "use_spheroid" = false), named_opt!(String, "endcap" = "ROUND"), named_opt!(String, "side" = "BOTH")] -> Geography),
        ],
    },
    StBufferwithtolerance => "st_bufferwithtolerance" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Float64), Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Float64, "tolerance_meters") }, pos_or_named!(Bool, "use_spheroid" = false), named_opt!(String, "endcap" = "ROUND"), named_opt!(String, "side" = "BOTH")] -> Geography),
        ],
    },
    StCentroid => "st_centroid" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StCentroidAgg => "st_centroid_agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StClosestpoint => "st_closestpoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Geography), opt!(Bool)] -> Geography),
        ],
    },
    StClusterdbscan => "st_clusterdbscan" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: WindowSupport { ordering: WindowOrdering::Optional, framing: false, null_handling: false },
        signatures: &[
            sig!([req!(Geography), constrained(req!(Float64), &NOT_AGGREGATE_NON_NEGATIVE), constrained(req!(Int64), &NOT_AGGREGATE_NON_NEGATIVE)] -> Int64),
        ],
    },
    StContains => "st_contains" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StConvexhull => "st_convexhull" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StCoveredby => "st_coveredby" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StCovers => "st_covers" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StDifference => "st_difference" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_GEOGRAPHY,
    },
    StDimension => "st_dimension" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_INT64,
    },
    StDisjoint => "st_disjoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StDistance => "st_distance" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_MEASURE,
    },
    StDump => "st_dump" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), opt!(Int64)] -> ArrayGeography),
        ],
    },
    StDwithin => "st_dwithin" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Geography), req!(Float64), opt!(Bool)] -> Bool),
        ],
    },
    StEndpoint => "st_endpoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StEquals => "st_equals" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StExtent => "st_extent" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: GEOGRAPHY_TO_BOUNDING_BOX,
    },
    StExteriorring => "st_exteriorring" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StGeogfrom => "st_geogfrom" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Bytes)] -> Geography),
            sig!([req!(String)] -> Geography),
        ],
    },
    StGeogfromgeojson => "st_geogfromgeojson" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(String)] -> Geography),
            sig!([req!(String), constrained(named_opt!(Bool, "make_valid" = false), &MUST_BE_LITERAL_OR_PARAMETER)] -> Geography),
        ],
    },
    StGeogfromtext => "st_geogfromtext" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(String), constrained(opt!(Bool), &MUST_BE_LITERAL_OR_PARAMETER)] -> Geography),
            sig!([
                req!(String),
                constrained(named_opt!(Bool, "oriented" = false), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Bool, "planar" = false), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Bool, "make_valid" = false), &MUST_BE_LITERAL_OR_PARAMETER)
            ] -> Geography),
        ],
    },
    StGeogfromwkb => "st_geogfromwkb" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Bytes)] -> Geography),
            sig!([req!(String)] -> Geography),
            sig!([req!(Bytes), constrained(named_opt!(Bool, "oriented" = false), &MUST_BE_LITERAL_OR_PARAMETER), constrained(named_opt!(Bool, "planar" = false), &MUST_BE_LITERAL_OR_PARAMETER), constrained(named_opt!(Bool, "make_valid" = false), &MUST_BE_LITERAL_OR_PARAMETER)] -> Geography),
            sig!([req!(String), constrained(named_opt!(Bool, "oriented" = false), &MUST_BE_LITERAL_OR_PARAMETER), constrained(named_opt!(Bool, "planar" = false), &MUST_BE_LITERAL_OR_PARAMETER), constrained(named_opt!(Bool, "make_valid" = false), &MUST_BE_LITERAL_OR_PARAMETER)] -> Geography),
        ],
    },
    StGeogpoint => "st_geogpoint" = Scalar {
        constant_expression: OptionRefusedAndColumnDefault,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Float64), req!(Float64)] -> Geography),
        ],
    },
    StGeogpointfromgeohash => "st_geogpointfromgeohash" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(String)] -> Geography),
        ],
    },
    StGeohash => "st_geohash" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_WITH_PRECISION_TO_STRING,
    },
    StGeometrytype => "st_geometrytype" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_STRING,
    },
    StHausdorffdistance => "st_hausdorffdistance" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Geography), named_opt!(Bool, "directed" = false)] -> Float64),
        ],
    },
    StHausdorffdwithin => "st_hausdorffdwithin" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Geography), req!(Float64), named_opt!(Bool, "directed" = false)] -> Bool),
        ],
    },
    StInteriorrings => "st_interiorrings" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography)] -> ArrayGeography),
        ],
    },
    StIntersection => "st_intersection" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_GEOGRAPHY,
    },
    StIntersects => "st_intersects" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StIntersectsbox => "st_intersectsbox" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Float64), req!(Float64), req!(Float64), req!(Float64)] -> Bool),
        ],
    },
    StIsclosed => "st_isclosed" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_BOOL,
    },
    StIscollection => "st_iscollection" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_BOOL,
    },
    StIsempty => "st_isempty" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_BOOL,
    },
    StIsring => "st_isring" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_BOOL,
    },
    StLength => "st_length" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_MEASURE,
    },
    StLineinterpolatepoint => "st_lineinterpolatepoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_AND_FLOAT64_TO_GEOGRAPHY,
    },
    StLinelocatepoint => "st_linelocatepoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_FLOAT64,
    },
    StLinesubstring => "st_linesubstring" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Float64), req!(Float64)] -> Geography),
        ],
    },
    StMakeline => "st_makeline" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY,
    },
    StMakepolygon => "st_makepolygon" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), opt!(ArrayGeography)] -> Geography),
        ],
    },
    StMakepolygonoriented => "st_makepolygonoriented" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(ArrayGeography)] -> Geography),
        ],
    },
    StMaxdistance => "st_maxdistance" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_MEASURE,
    },
    StNearestNeighbors => "st_nearest_neighbors" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(Any1), req!(Geography), req!(Geography), req!(Int64)] -> NearestNeighborsStruct),
        ],
    },
    StNpoints => "st_npoints" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_INT64,
    },
    StNumgeometries => "st_numgeometries" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_INT64,
    },
    StNumpoints => "st_numpoints" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_INT64,
    },
    StPerimeter => "st_perimeter" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_MEASURE,
    },
    StPointn => "st_pointn" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([req!(Geography), req!(Int64)] -> Geography),
        ],
    },
    StRegionstats => "st_regionstats" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("bigquerygooglesql:st_regionstats"), ..CALL },
        signatures: &[
            sig!([req!(Geography), req!(String), pos_or_named!(String, "band"), named_opt!(String, "include"), named_opt!(Json, "options")] -> GeographyRegionStats),
        ],
    },
    StSimplify => "st_simplify" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_AND_FLOAT64_TO_GEOGRAPHY,
    },
    StSnaptogrid => "st_snaptogrid" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_AND_FLOAT64_TO_GEOGRAPHY,
    },
    StStartpoint => "st_startpoint" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StTouches => "st_touches" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StUnion => "st_union" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY,
    },
    StUnionAgg => "st_union_agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: GEOGRAPHY_TO_GEOGRAPHY,
    },
    StWithin => "st_within" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_PAIR_TO_BOOL,
    },
    StX => "st_x" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_FLOAT64,
    },
    StY => "st_y" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: GEOGRAPHY_TO_FLOAT64,
    },
    StddevSamp => "stddev_samp" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        aliases: &["stddev"],
        signatures: UNARY_STATISTIC,
    },
    String => "string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Timestamp), opt!(String)] -> String),
            sig!([req!(Date)] -> String),
            sig!([req!(Time)] -> String),
            sig!([req!(Datetime)] -> String),
            sig!([req!(Json)] -> String),
        ],
    },
    StringAgg => "string_agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        order_by_arguments: true,
        signatures: &[
            sig!([req!(String)] -> String),
            sig!([req!(String), constrained(req!(String), &NON_NULL_NON_AGGREGATE)] -> String),
            sig!([req!(Bytes)] -> Bytes),
            sig!([req!(Bytes), constrained(req!(Bytes), &NON_NULL_NON_AGGREGATE)] -> Bytes),
        ],
    },
    Strpos => "strpos" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation: Operates,
        signatures: &[
            sig!([req!(String), req!(String)] -> Int64),
            sig!([req!(Bytes), req!(Bytes)] -> Int64),
        ],
    },
    Substr => "substr" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        aliases: &["substring"],
        signatures: &[
            sig!([req!(String), req!(Int64), opt!(Int64)] -> String),
            sig!([req!(Bytes), req!(Int64), opt!(Int64)] -> Bytes),
        ],
    },
    Sum => "sum" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Uint64)] -> Uint64),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Interval)] -> Interval),
        ],
    },
    Tan => "tan" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    Tanh => "tanh" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: DOUBLE_TO_DOUBLE, },
    TextAnalyze => "text_analyze" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:TEXT_ANALYZE"), ..CALL },
        wraps_array_result: true,
        signatures: &[sig!([req!(String), named_opt!(String, "analyzer"), named_opt!(String, "analyzer_options")] -> ArrayString)],
    },
    TfIdf => "tf_idf" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:TF_IDF"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        wraps_array_result: true,
        signatures: &[sig!([req!(ArrayString), constrained(opt!(Int64), &TF_IDF_VOCABULARY_SIZE), constrained(opt!(Int64), &NOT_AGGREGATE_NON_NEGATIVE)] -> ArrayIndexValue)],
    },
    Time => "time" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64), req!(Int64), req!(Int64)] -> Time),
            sig!([req!(Timestamp), opt!(String)] -> Time),
            sig!([req!(Datetime)] -> Time),
            sig!([req!(Time)] -> Time),
        ],
    },
    TimeAdd => "time_add" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartTimeAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TIME_SHIFT_BY_PART,
    },
    TimeDiff => "time_diff" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartDiff,
        special_args: SpecialArgumentFamily::DateDiff,
        signatures: &[
            sig!([req!(Time), req!(Time), req!(DatePart)] -> Int64),
        ],
    },
    TimeSub => "time_sub" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartTimeAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TIME_SHIFT_BY_PART,
    },
    TimeTrunc => "time_trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartTrunc,
        special_args: SpecialArgumentFamily::DateTrunc,
        signatures: &[
            sig!([req!(Time), req!(DatePart)] -> Time),
        ],
    },
    Timestamp => "timestamp" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String), opt!(String)] -> Timestamp),
            sig!([req!(Date), opt!(String)] -> Timestamp),
            sig!([req!(Datetime), opt!(String)] -> Timestamp),
            sig!([req!(Timestamp)] -> Timestamp),
        ],
    },
    TimestampAdd => "timestamp_add" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_TIMESTAMP_FIRST,
    },
    TimestampBucket => "timestamp_bucket" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: TEMPORAL_BUCKET_TIMESTAMP_FIRST,
    },
    TimestampDiff => "timestamp_diff" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        post: ArgumentCheck::DatePartDiff,
        special_args: SpecialArgumentFamily::DateDiff,
        signatures: &[
            sig!([req!(Timestamp), req!(Timestamp), req!(DatePart)] -> Int64),
            sig!([req!(Datetime), req!(Datetime), req!(DatePart)] -> Int64, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    TimestampFromUnixMicros => "timestamp_from_unix_micros" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampFromUnixMillis => "timestamp_from_unix_millis" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampFromUnixSeconds => "timestamp_from_unix_seconds" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        suggestible: false,
        signatures: INT64_OR_TIMESTAMP_TO_TIMESTAMP,
    },
    TimestampMicros => "timestamp_micros" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: INT64_TO_TIMESTAMP,
    },
    TimestampMillis => "timestamp_millis" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: INT64_TO_TIMESTAMP,
    },
    TimestampSeconds => "timestamp_seconds" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: INT64_TO_TIMESTAMP,
    },
    TimestampSub => "timestamp_sub" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        sql: Sql { render: Render::DateAddOrSub, ..CALL },
        pre: ArgumentCheck::DatePartAddSub,
        special_args: SpecialArgumentFamily::DateAdd,
        signatures: TEMPORAL_SHIFT_TIMESTAMP_FIRST,
    },
    TimestampTrunc => "timestamp_trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        pre: ArgumentCheck::DatePartTrunc,
        special_args: SpecialArgumentFamily::DateTrunc,
        signatures: &[
            sig!([req!(Timestamp), req!(DatePart), opt!(String)] -> Timestamp),
            sig!([req!(Datetime), req!(DatePart)] -> Datetime, NoLiteralOrParameterStringAtFirstOrSecond),
        ],
    },
    ToBase32 => "to_base32" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_STRING,
    },
    ToBase64 => "to_base64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_STRING,
    },
    ToCodePoints => "to_code_points" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(String)] -> ArrayInt64),
            sig!([req!(Bytes)] -> ArrayInt64),
        ],
    },
    ToHex => "to_hex" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_STRING,
    },
    ToJson => "to_json" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([
                req!(Any1),
                named_opt!(Bool, "stringify_wide_numbers" = false),
            ] -> Json),
        ],
    },
    ToJsonString => "to_json_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        collation_propagation: NoArgument,
        signatures: &[
            sig!([req!(Any1), opt!(Bool)] -> String),
        ],
    },
    Translate => "translate" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation: Rejects,
        signatures: TEXT_TRIPLE_TO_SAME_TYPE,
    },
    Trim => "trim" = Scalar { constant_expression: NoOptionRefusal, safe: BigQueryAllows, script_evaluation: Fold, signatures: TRIM_LIKE, },
    Trunc => "trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Float32), req!(Int64)] -> Float32),
            sig!([req!(Float64), req!(Int64)] -> Float64),
            sig!([req!(Numeric), req!(Int64)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(Int64)] -> BigNumeric, BigNumeric),
        ],
    },
    Typeof => "typeof" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        collation_propagation: NoArgument,
        signatures: &[
            sig!([req!(Arbitrary)] -> String),
        ],
    },
    Unicode => "unicode" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: STRING_TO_INT64,
    },
    UnixDate => "unix_date" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Date)] -> Int64),
        ],
    },
    UnixMicros => "unix_micros" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TIMESTAMP_TO_INT64,
    },
    UnixMillis => "unix_millis" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TIMESTAMP_TO_INT64,
    },
    UnixSeconds => "unix_seconds" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TIMESTAMP_TO_INT64,
    },
    Upper => "upper" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: TEXT_TO_SAME_TYPE,
    },
    VarPop => "var_pop" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: UNARY_STATISTIC,
    },
    VarSamp => "var_samp" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        aliases: &["variance"],
        signatures: UNARY_STATISTIC,
    },
    AeadDecryptBytes => "aead.decrypt_bytes" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: DECRYPT_BYTES,
    },
    AeadDecryptString => "aead.decrypt_string" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: DECRYPT_STRING,
    },
    AeadEncrypt => "aead.encrypt" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, volatile: true, signatures: ENCRYPT,
    },
    AeadEnvelopeDecryptBytes => "aead.envelope_decrypt_bytes" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: &[sig!([req!(String), req!(Bytes), req!(Bytes), req!(Bytes)] -> Bytes)],
    },
    AeadEnvelopeDecryptString => "aead.envelope_decrypt_string" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: &[sig!([req!(String), req!(Bytes), req!(Bytes), req!(String)] -> String)],
    },
    AeadEnvelopeEncrypt => "aead.envelope_encrypt" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, volatile: true, signatures: &[sig!([req!(String), req!(Bytes), req!(String), req!(String)] -> Bytes), sig!([req!(String), req!(Bytes), req!(Bytes), req!(Bytes)] -> Bytes)],
    },
    AiAgg => "ai.agg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.AGG"), ..CALL },
        signatures: &[
            sig!([
                req!(Any1),
                req!(Any2),
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
            sig!([
                req!(Any1),
                req!(Any2),
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "output_schema"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiClassify => "ai.classify" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.CLASSIFY"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "input") },
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any2, "categories") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
                named_opt!(ArrayAny4, "embeddings"),
                named_opt!(ArrayAny3, "examples"),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "optimization_mode"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "input") },
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any2, "categories") },
                Param { cardinality: ArgumentCardinality::Required, ..named_opt!(String, "output_mode") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
                named_opt!(ArrayAny4, "embeddings"),
                named_opt!(ArrayAny3, "examples"),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "optimization_mode"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiCountTokens => "ai.count_tokens" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.COUNT_TOKENS"), ..CALL },
        signatures: &[
            sig!([
                req!(String),
                named_opt!(String, "endpoint"),
                named_opt!(String, "title"),
                named_opt!(String, "model"),
            ] -> ProductResult),
        ],
    },
    AiEmbed => "ai.embed" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.EMBED"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "content") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "task_type"), &MUST_BE_LITERAL_OR_PARAMETER),
                named_opt!(String, "title"),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "content") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "content") },
                Param { cardinality: ArgumentCardinality::Required, ..named_opt!(String, "model") },
                constrained(named_opt!(String, "task_type"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiGenerate => "ai.generate" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.GENERATE"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Arbitrary, "prompt") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "output_schema"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "request_type"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiGenerateBool => "ai.generate_bool" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.GENERATE_BOOL"), ..CALL },
        signatures: AI_GENERATE_SCALAR,
    },
    AiGenerateDouble => "ai.generate_double" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.GENERATE_DOUBLE"), ..CALL },
        signatures: AI_GENERATE_SCALAR,
    },
    AiGenerateInt => "ai.generate_int" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.GENERATE_INT"), ..CALL },
        signatures: AI_GENERATE_SCALAR,
    },
    AiIf => "ai.if" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.IF"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "prompt") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
                named_opt!(ArrayAny2, "embeddings"),
                named_opt!(ArrayAny3, "examples"),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "optimization_mode"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiScore => "ai.score" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.SCORE"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "prompt") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Float64, "max_error_ratio"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
        ],
    },
    AiSimilarity => "ai.similarity" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.SIMILARITY"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any1, "content1") },
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(Any2, "content2") },
                constrained(named_opt!(String, "connection_id"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(String, "endpoint"), &MUST_BE_LITERAL_OR_PARAMETER),
                constrained(named_opt!(Json, "model_params"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> ProductResult),
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "content1") },
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "content2") },
                Param { cardinality: ArgumentCardinality::Required, ..named_opt!(String, "model") },
            ] -> ProductResult),
        ],
    },
    AiTranslate => "ai.translate" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:AI.TRANSLATE"), ..CALL },
        signatures: &[
            sig!([
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "content") },
                Param { cardinality: ArgumentCardinality::Required, ..pos_or_named!(String, "target_language") },
                named_opt!(String, "source_language"),
                constrained(named_opt!(String, "model"), &ANALYSIS_TIME_CONSTANT),
                constrained(named_opt!(Bool, "return_details"), &ANALYSIS_TIME_CONSTANT),
                constrained(named_opt!(Json, "options"), &ANALYSIS_TIME_CONSTANT),
            ] -> ProductResult),
        ],
    },
    HllCountExtract => "hll_count.extract" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryAllows, script_evaluation: Fold,
        signatures: BYTES_TO_INT64,
    },
    HllCountInit => "hll_count.init" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        collation: Operates,
        signatures: &[
            sig!([req!(Int64), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes),
            sig!([req!(Uint64), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes),
            sig!([req!(Numeric), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes, Numeric),
            sig!([req!(BigNumeric), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes, BigNumeric),
            sig!([req!(String), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes),
            sig!([req!(Bytes), constrained(opt!(Int64), &HLL_PRECISION)] -> Bytes),
        ],
    },
    HllCountMerge => "hll_count.merge" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BYTES_TO_INT64,
    },
    HllCountMergePartial => "hll_count.merge_partial" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BYTES_TO_BYTES,
    },
    KeysAddKeyFromRawBytes => "keys.add_key_from_raw_bytes" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, pre: ArgumentCheck::RawKeyType(1), signatures: &[sig!([req!(Bytes), req!(String), req!(Bytes)] -> Bytes)],
    },
    KeysKeysetChain => "keys.keyset_chain" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred,
        signatures: &[
            sig!([constrained(req!(String), &NON_NULL_NON_AGGREGATE), constrained(req!(Bytes), &NON_NULL_CONSTANT_EXPRESSION), req!(Bytes)] -> StructKeysetChain),
            sig!([constrained(req!(String), &NON_NULL_NON_AGGREGATE), constrained(req!(Bytes), &NON_NULL_CONSTANT_EXPRESSION)] -> StructKeysetChain),
        ],
    },
    KeysKeysetFromJson => "keys.keyset_from_json" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: STRING_TO_BYTES,
    },
    KeysKeysetLength => "keys.keyset_length" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: BYTES_TO_INT64,
    },
    KeysKeysetToJson => "keys.keyset_to_json" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, signatures: BYTES_TO_STRING,
    },
    KeysNewKeyset => "keys.new_keyset" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, pre: ArgumentCheck::KeysetKeyType(0), volatile: true, signatures: STRING_TO_BYTES,
    },
    KeysNewWrappedKeyset => "keys.new_wrapped_keyset" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred, pre: ArgumentCheck::KeysetKeyType(1), volatile: true, signatures: &[sig!([req!(String), req!(String)] -> Bytes)],
    },
    KeysRewrapKeyset => "keys.rewrap_keyset" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred, volatile: true, signatures: &[sig!([req!(String), req!(String), req!(Bytes)] -> Bytes)],
    },
    KeysRotateKeyset => "keys.rotate_keyset" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryAllows, script_evaluation: Deferred, pre: ArgumentCheck::KeysetKeyType(1), volatile: true, signatures: &[sig!([req!(Bytes), req!(String)] -> Bytes)],
    },
    KeysRotateWrappedKeyset => "keys.rotate_wrapped_keyset" = Scalar {
        constant_expression: OptionRefused,
        safe: BigQueryRefuses, script_evaluation: Deferred, pre: ArgumentCheck::KeysetKeyType(2), volatile: true, signatures: &[sig!([req!(String), req!(Bytes), req!(String)] -> Bytes)],
    },
    KllQuantilesExtractFloat64 => "kll_quantiles.extract_float64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        suggestible: false,
        signatures: &[sig!([req!(Bytes), constrained(req!(Int64), &KLL_QUANTILE_COUNT)] -> ArrayFloat64)],
    },
    KllQuantilesExtractInt64 => "kll_quantiles.extract_int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Bytes), constrained(req!(Int64), &KLL_QUANTILE_COUNT)] -> ArrayInt64)],
    },
    KllQuantilesExtractPointFloat64 => "kll_quantiles.extract_point_float64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        suggestible: false,
        signatures: &[sig!([req!(Bytes), constrained(req!(Float64), &KLL_PHI)] -> Float64)],
    },
    KllQuantilesExtractPointInt64 => "kll_quantiles.extract_point_int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Bytes), constrained(req!(Float64), &KLL_PHI)] -> Int64)],
    },
    KllQuantilesInitFloat64 => "kll_quantiles.init_float64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        suggestible: false,
        signatures: &[sig!([
            req!(Float64),
            constrained(opt!(Int64 = 1000), &NON_NULL_NON_AGGREGATE),
            named_opt!(Int64, "weight" = 1),
        ] -> Bytes)],
    },
    KllQuantilesInitInt64 => "kll_quantiles.init_int64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[sig!([
            req!(Int64),
            constrained(opt!(Int64 = 1000), &NON_NULL_NON_AGGREGATE),
            named_opt!(Int64, "weight" = 1),
        ] -> Bytes)],
    },
    KllQuantilesMergeFloat64 => "kll_quantiles.merge_float64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        suggestible: false,
        signatures: &[sig!([req!(Bytes), constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> ArrayFloat64)],
    },
    KllQuantilesMergeInt64 => "kll_quantiles.merge_int64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[sig!([req!(Bytes), constrained(req!(Int64), &NOT_AGGREGATE_POSITIVE)] -> ArrayInt64)],
    },
    KllQuantilesMergePartial => "kll_quantiles.merge_partial" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: BYTES_TO_BYTES,
    },
    KllQuantilesMergePointFloat64 => "kll_quantiles.merge_point_float64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        suggestible: false,
        signatures: &[sig!([req!(Bytes), constrained(req!(Float64), &PERCENTILE)] -> Float64)],
    },
    KllQuantilesMergePointInt64 => "kll_quantiles.merge_point_int64" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: NonScalar,
        window: AGGREGATE_WINDOW,
        signatures: &[sig!([req!(Bytes), constrained(req!(Float64), &PERCENTILE)] -> Int64)],
    },
    MlBagOfWords => "ml.bag_of_words" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.BAG_OF_WORDS"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: ML_ARRAY_ENCODER,
    },
    MlBucketize => "ml.bucketize" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.BUCKETIZE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(Float64), req!(ArrayAny1), constrained(opt!(Bool), &NON_NULL_NON_AGGREGATE), constrained(opt!(String), &NON_NULL_NON_AGGREGATE)] -> String),
        ],
    },
    MlConvertColorSpace => "ml.convert_color_space" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.CONVERT_COLOR_SPACE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(MlImageFloat64), req!(String)] -> MlImageFloat64),
            sig!([req!(MlImageInt64), req!(String)] -> MlImageFloat64),
        ],
    },
    MlConvertImageType => "ml.convert_image_type" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.CONVERT_IMAGE_TYPE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(MlImageFloat64)] -> MlImageInt64),
        ],
    },
    MlDecodeImage => "ml.decode_image" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.DECODE_IMAGE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(Bytes)] -> MlImageFloat64),
        ],
    },
    MlDistance => "ml.distance" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.DISTANCE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(ArrayAny1), req!(ArrayAny2), constrained(opt!(String), &NON_NULL_NON_AGGREGATE)] -> Float64),
        ],
    },
    MlFeatureCross => "ml.feature_cross" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.FEATURE_CROSS"), ..CALL },
        signatures: ML_STRUCT_EXPANSION,
    },
    MlHashBucketize => "ml.hash_bucketize" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.HASH_BUCKETIZE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(String), constrained(req!(Int64), &NON_NULL_NON_AGGREGATE)] -> Int64),
        ],
    },
    MlImputer => "ml.imputer" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.IMPUTER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(String), constrained(req!(String), &NON_NULL_NON_AGGREGATE)] -> String),
            sig!([req!(Float64), constrained(req!(String), &NON_NULL_NON_AGGREGATE)] -> Float64),
        ],
    },
    MlLabelEncoder => "ml.label_encoder" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.LABEL_ENCODER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(String), constrained(opt!(Int64), &ML_VOCABULARY_LIMIT), constrained(opt!(Int64), &NON_NULL_NON_AGGREGATE)] -> Int64),
        ],
    },
    MlLpNorm => "ml.lp_norm" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.LP_NORM"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(ArrayAny1), constrained(opt!(Float64), &NON_NULL_NON_AGGREGATE)] -> Float64),
        ],
    },
    MlMaxAbsScaler => "ml.max_abs_scaler" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.MAX_ABS_SCALER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: DOUBLE_TO_DOUBLE,
    },
    MlMinMaxScaler => "ml.min_max_scaler" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.MIN_MAX_SCALER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: DOUBLE_TO_DOUBLE,
    },
    MlMultiHotEncoder => "ml.multi_hot_encoder" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.MULTI_HOT_ENCODER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: ML_ARRAY_ENCODER,
    },
    MlNgrams => "ml.ngrams" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.NGRAMS"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(ArrayString), constrained(opt!(ArrayInt64), &NON_NULL_NON_AGGREGATE), constrained(opt!(String), &NON_NULL_NON_AGGREGATE)] -> ArrayString),
        ],
    },
    MlNormalizer => "ml.normalizer" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.NORMALIZER"), ..CALL },
        signatures: &[
            sig!([req!(ArrayAny1), constrained(opt!(Float64), &NON_NULL_NON_AGGREGATE)] -> ProductResult),
        ],
    },
    MlOneHotEncoder => "ml.one_hot_encoder" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.ONE_HOT_ENCODER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(String), constrained(opt!(String), &NON_NULL_NON_AGGREGATE), constrained(opt!(Int64), &ML_VOCABULARY_LIMIT), constrained(opt!(Int64), &NON_NULL_NON_AGGREGATE)] -> MlSparse),
        ],
    },
    MlPolynomialExpand => "ml.polynomial_expand" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.POLYNOMIAL_EXPAND"), ..CALL },
        signatures: ML_STRUCT_EXPANSION,
    },
    MlQuantileBucketize => "ml.quantile_bucketize" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.QUANTILE_BUCKETIZE"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(Float64), constrained(req!(Int64), &ML_QUANTILE_BUCKET_COUNT), constrained(opt!(String), &NON_NULL_NON_AGGREGATE)] -> String),
        ],
    },
    MlResizeImage => "ml.resize_image" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.RESIZE_IMAGE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(MlImageFloat64), req!(Int64), req!(Int64), req!(Bool)] -> MlImageFloat64),
            sig!([req!(MlImageInt64), req!(Int64), req!(Int64), req!(Bool)] -> MlImageInt64),
        ],
    },
    MlRobustScaler => "ml.robust_scaler" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.ROBUST_SCALER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(Float64), constrained(opt!(ArrayInt64), &NON_NULL_NON_AGGREGATE), constrained(opt!(Bool), &NON_NULL_NON_AGGREGATE), constrained(opt!(Bool), &NON_NULL_NON_AGGREGATE)] -> Float64),
        ],
    },
    MlStandardScaler => "ml.standard_scaler" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.STANDARD_SCALER"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: DOUBLE_TO_DOUBLE,
    },
    MlTfdvValidate => "ml.tfdv_validate" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.TFDV_VALIDATE"), ..CALL },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(Json), req!(Json), opt!(String), opt!(Float64), opt!(String), opt!(Float64), opt!(String), opt!(ArrayTfdvThreshold)] -> Json),
        ],
    },
    MlTfIdf => "ml.tf_idf" = AnalyticOnly {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses,
        safe_qualified_name: true, script_evaluation: NonScalar,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:ML.TF_IDF"), ..CALL },
        window: WindowSupport { ordering: WindowOrdering::Unsupported, framing: false, null_handling: false },
        final_check: ArgumentCheck::ProductBuiltin,
        signatures: &[
            sig!([req!(ArrayString), constrained(opt!(Int64), &TF_IDF_VOCABULARY_SIZE), constrained(opt!(Int64), &NOT_AGGREGATE_NON_NEGATIVE)] -> MlSparse),
        ],
    },
    NetHost => "net.host" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: STRING_TO_STRING,
    },
    NetIpFromString => "net.ip_from_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: STRING_TO_BYTES,
    },
    NetIpInNet => "net.ip_in_net" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        signatures: &[sig!([req!(String), req!(String)] -> Bool)],
    },
    NetIpNetMask => "net.ip_net_mask" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Int64), req!(Int64)] -> Bytes)],
    },
    NetIpToString => "net.ip_to_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_STRING,
    },
    NetIpTrunc => "net.ip_trunc" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Bytes), req!(Int64)] -> Bytes)],
    },
    NetIpv4FromInt64 => "net.ipv4_from_int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: &[sig!([req!(Int64)] -> Bytes)],
    },
    NetIpv4ToInt64 => "net.ipv4_to_int64" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: BYTES_TO_INT64,
    },
    NetPublicSuffix => "net.public_suffix" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: STRING_TO_STRING,
    },
    NetRegDomain => "net.reg_domain" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: STRING_TO_STRING,
    },
    NetSafeIpFromString => "net.safe_ip_from_string" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: BigQueryRefuses, script_evaluation: Fold,
        signatures: STRING_TO_BYTES,
    },
    ObjFetchMetadata => "obj.fetch_metadata" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:OBJ.FETCH_METADATA"), ..CALL },
        signatures: &[
            sig!([req!(ObjectRef)] -> ObjectRef),
            sig!([req!(ArrayObjectRef)] -> ArrayObjectRef),
        ],
    },
    ObjGetAccessUrl => "obj.get_access_url" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:OBJ.GET_ACCESS_URL"), ..CALL },
        signatures: &[
            sig!([req!(ObjectRef), req!(String)] -> Json),
            sig!([req!(ObjectRef), req!(String), req!(Interval)] -> Json),
            sig!([req!(ArrayObjectRef), req!(String), opt!(Interval)] -> ArrayJson),
        ],
    },
    ObjGetReadUrl => "obj.get_read_url" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:OBJ.GET_READ_URL"), ..CALL },
        signatures: &[
            sig!([req!(ObjectRef)] -> ObjectReadUrl),
            sig!([req!(ArrayObjectRef)] -> ArrayObjectReadUrl),
        ],
    },
    ObjMakeRef => "obj.make_ref" = Scalar {
        constant_expression: OptionUnavailable,
        safe: BigQueryRefuses, script_evaluation: Deferred,
        sql: Sql { name: Some("BIGQUERYGOOGLESQL:OBJ.MAKE_REF"), ..CALL },
        signatures: &[
            sig!([req!(String), pos_or_named!(String, "authorizer"), named_opt!(String, "version")] -> ObjectRef),
            sig!([req!(String), pos_or_named!(String, "authorizer"), named_opt!(String, "version"), named_opt!(Json, "details")] -> ObjectRef),
            sig!([req!(Json)] -> ObjectRef),
            sig!([req!(ObjectRef), req!(String)] -> ObjectRef),
        ],
    },
    InternalAdd => "$add" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("+"), operator: true, render: Render::Infix, ..CALL },
        signatures: &[
            sig!([req!(Int64), req!(Int64)] -> Int64),
            sig!([req!(Uint64), req!(Uint64)] -> Uint64),
            sig!([req!(Float64), req!(Float64)] -> Float64, FloatingPoint),
            sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Date), req!(Int64)] -> Date),
            sig!([req!(Int64), req!(Date)] -> Date),
            sig!([req!(Timestamp), req!(Interval)] -> Timestamp),
            sig!([req!(Interval), req!(Timestamp)] -> Timestamp),
            sig!([req!(Date), req!(Interval)] -> Datetime),
            sig!([req!(Interval), req!(Date)] -> Datetime),
            sig!([req!(Datetime), req!(Interval)] -> Datetime),
            sig!([req!(Interval), req!(Datetime)] -> Datetime),
            sig!([req!(Interval), req!(Interval)] -> Interval),
        ],
    },
    InternalAnd => "$and" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Infix, ..CALL },
        signatures: LOGICAL_VARIADIC,
    },
    InternalArrayAtOffset => "$array_at_offset" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("array[offset()]"), ..CALL },
        array_element_arguments: &[0],
    },
    InternalArrayAtOrdinal => "$array_at_ordinal" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("array[ordinal()]"), ..CALL },
        array_element_arguments: &[0],
    },
    InternalBetween => "$between" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Between, ..CALL },
        post: ArgumentCheck::Ordering("BETWEEN"),
        collation: Operates,
        signatures: &[
            sig!([req!(Any1), req!(Any1), req!(Any1)] -> Bool),
        ],
    },
    InternalBitwiseAnd => "$bitwise_and" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("&"), operator: true, render: Render::Infix, ..CALL },
        signatures: BITWISE_BINARY,
    },
    InternalBitwiseLeftShift => "$bitwise_left_shift" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("<<"), operator: true, render: Render::Infix, ..CALL },
        signatures: BITWISE_SHIFT,
    },
    InternalBitwiseNot => "$bitwise_not" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("~"), operator: true, render: Render::PreUnary("~"), ..CALL },
        signatures: &[
            sig!([req!(Int32)] -> Int32),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Uint32)] -> Uint32),
            sig!([req!(Uint64)] -> Uint64),
            sig!([req!(Bytes)] -> Bytes),
        ],
    },
    InternalBitwiseOr => "$bitwise_or" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("|"), operator: true, render: Render::Infix, ..CALL },
        signatures: BITWISE_BINARY,
    },
    InternalBitwiseRightShift => "$bitwise_right_shift" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some(">>"), operator: true, render: Render::Infix, ..CALL },
        signatures: BITWISE_SHIFT,
    },
    InternalBitwiseXor => "$bitwise_xor" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("^"), operator: true, render: Render::Infix, ..CALL },
        signatures: BITWISE_BINARY,
    },
    InternalCaseNoValue => "$case_no_value" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("case"), ..CALL },
        collation_propagation: CaseResults,
    },
    InternalCaseWithValue => "$case_with_value" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("case"), ..CALL },
        collation: OperatesOnCaseComparands,
        collation_propagation: CaseWithValueResults,
    },
    InternalConcatOp => "$concat_op" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("||"), operator: true, render: Render::Infix, ..CALL },
        pre: ArgumentCheck::PathConcatenation,
        signatures: &[
            sig!([concat_coercible(req!(String)), concat_coercible(rep!(String))] -> String),
            sig!([req!(Bytes), rep!(Bytes)] -> Bytes),
            sig!([req!(ArrayAny1), rep!(ArrayAny1)] -> ArrayAny1),
            sig!([req!(GraphPath), rep!(GraphPath)] -> GraphPath),
        ],
    },
    InternalCountStar => "$count_star" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql {
            name: Some("count(*)"),
            ..CALL
        },
        window: AGGREGATE_WINDOW,
        signatures: NO_ARGS_TO_INT64,
    },
    InternalDifferentialPrivacyApproxCountDistinct => "$differential_privacy_approx_count_distinct" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("approx_count_distinct"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[sig!([
            constrained(req!(Any1), &SUPPORTS_GROUPING),
            named_opt!(
                DifferentialPrivacyCountDistinctContributionBoundingStrategy,
                "contribution_bounding_strategy"
            ),
            named_opt!(Int64, "max_contributions_per_group")
        ] -> Int64)],
    },
    InternalDifferentialPrivacyApproxQuantiles => "$differential_privacy_approx_quantiles" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("approx_quantiles"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req!(Float64),
                req!(Int64),
                constrained(
                    Param {
                        cardinality: ArgumentCardinality::Required,
                        ..named_opt!(StructFloat64Pair, "contribution_bounds_per_row")
                    },
                    &MUST_BE_LITERAL_OR_PARAMETER,
                ),
            ] -> ArrayFloat64),
        ],
    },
    InternalDifferentialPrivacyAvg => "$differential_privacy_avg" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("avg"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req!(Float64),
                constrained(named_opt!(StructFloat64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Float64),
            sig!([
                req!(Numeric),
                constrained(named_opt!(StructNumericPair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Numeric, Numeric),
        ],
        report_signatures: &[sig!([
            req!(Float64),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            constrained(named_opt!(StructFloat64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyCount => "$differential_privacy_count" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("count"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req!(Any2),
                constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Int64),
        ],
        report_signatures: &[sig!([
            req!(Any2),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyCountStar => "$differential_privacy_count_star" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("count(*)"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Int64),
        ],
        report_signatures: &[sig!([
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyPercentileCont => "$differential_privacy_percentile_cont" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("percentile_cont"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req!(Float64),
                constrained(req!(Float64), &PERCENTILE),
                constrained(named_opt!(StructFloat64Pair, "contribution_bounds_per_row"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Float64),
        ],
    },
    InternalDifferentialPrivacyStddevPop => "$differential_privacy_stddev_pop" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("stddev_pop"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW,
    },
    InternalDifferentialPrivacySum => "$differential_privacy_sum" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("sum"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: &[
            sig!([
                req!(Int64),
                constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Int64),
            sig!([
                req!(Uint64),
                constrained(named_opt!(StructUint64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Uint64),
            sig!([
                req!(Float64),
                constrained(named_opt!(StructFloat64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Float64),
            sig!([
                req!(Numeric),
                constrained(named_opt!(StructNumericPair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
            ] -> Numeric, Numeric),
        ],
        report_signatures: &[sig!([
            req!(Int64),
            DIFFERENTIAL_PRIVACY_REPORT_FORMAT,
            constrained(named_opt!(StructInt64Pair, "contribution_bounds_per_group"), &MUST_BE_LITERAL_OR_PARAMETER),
        ] -> Json)],
    },
    InternalDifferentialPrivacyVarPop => "$differential_privacy_var_pop" = Aggregate {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: NonScalar,
        sql: Sql { name: Some("var_pop"), operator: true, no_match: NoMatch::DifferentialPrivacy, ..CALL },
        distinct: false,
        having_modifier: false,
        volatile: true,
        signatures: DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW,
    },
    InternalDivide => "$divide" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("/"), operator: true, render: Render::Infix, ..CALL },
        signatures: &[
            sig!([req!(Float64), req!(Float64)] -> Float64),
            sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Interval), req!(Int64)] -> Interval),
        ],
    },
    InternalEqual => "$equal" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("="), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Equality("Equality"),
        collation: Operates,
        signatures: EQUALITY,
    },
    InternalExtract => "$extract" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: extract_sql(None),
        signatures: &[
            sig!([req!(Date), req!(DatePart)] -> Int64),
            sig!([req!(Timestamp), req!(DatePart), opt!(String)] -> Int64),
            sig!([req!(Datetime), req!(DatePart)] -> Int64),
            sig!([req!(Time), req!(DatePart)] -> Int64),
            sig!([req!(Interval), req!(DatePart)] -> Int64),
        ],
    },
    InternalExtractDate => "$extract_date" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: extract_sql(Some("DATE")),
        signatures: &[
            sig!([req!(Timestamp), opt!(String)] -> Date),
            sig!([req!(Datetime)] -> Date),
        ],
    },
    InternalExtractDatetime => "$extract_datetime" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: extract_sql(Some("DATETIME")),
        signatures: &[
            sig!([req!(Timestamp), opt!(String)] -> Datetime),
        ],
    },
    InternalExtractTime => "$extract_time" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: extract_sql(Some("TIME")),
        signatures: &[
            sig!([req!(Timestamp), opt!(String)] -> Time),
            sig!([req!(Datetime)] -> Time),
        ],
    },
    InternalGreater => "$greater" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some(">"), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Ordering("Greater than"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalGreaterOrEqual => "$greater_or_equal" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some(">="), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Ordering("Greater than"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalIn => "$in" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, no_match: NoMatch::FirstAgainstTheRest(None), hide_signatures: true, ..CALL },
        post: ArgumentCheck::Equality("IN"),
        collation: Operates,
        signatures: &[
            sig!([req!(Any1), rep!(Any1)] -> Bool),
        ],
    },
    InternalInArray => "$in_array" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("in unnest"), operator: true, render: Render::Call, no_match: NoMatch::InlineOverAnArray(None), hide_signatures: true, },
        collation: Operates,
        array_element_arguments: &[1],
        signatures: &[
            sig!([req!(Any1), req!(ArrayAny1)] -> Bool),
        ],
    },
    InternalInterval => "$interval" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        signatures: &[
            sig!([req!(Int64), req!(DatePart)] -> Interval),
        ],
    },
    InternalIsDistinctFrom => "$is_distinct_from" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Infix, ..CALL },
        post: ArgumentCheck::Grouping("Grouping"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalIsFalse => "$is_false" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: None, operator: true, render: Render::PostUnary(" IS FALSE"), ..CALL },
        signatures: BOOL_TO_BOOL,
    },
    InternalIsNotDistinctFrom => "$is_not_distinct_from" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Infix, ..CALL },
        post: ArgumentCheck::Grouping("Grouping"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalIsNull => "$is_null" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: None, operator: true, render: Render::PostUnary(" IS NULL"), ..CALL },
        signatures: &[
            sig!([req!(Any1)] -> Bool),
        ],
    },
    InternalIsTrue => "$is_true" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: None, operator: true, render: Render::PostUnary(" IS TRUE"), ..CALL },
        signatures: BOOL_TO_BOOL,
    },
    InternalLess => "$less" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("<"), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Ordering("Less than"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalLessOrEqual => "$less_or_equal" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("<="), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Ordering("Less than"),
        collation: Operates,
        signatures: COMPARISON,
    },
    InternalLike => "$like" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Infix, no_match: NoMatch::Inline, ..CALL },
        collation: Operates,
        signatures: TEXT_PAIR_TO_BOOL,
    },
    InternalLikeAll => "$like_all" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { operator: true, no_match: NoMatch::FirstAgainstTheRest(None), hide_signatures: true, ..CALL },
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalLikeAllArray => "$like_all_array" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { name: Some("like all unnest"), operator: true, no_match: NoMatch::InlineOverAnArray(None), hide_signatures: true, ..CALL },
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalLikeAny => "$like_any" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { operator: true, no_match: NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME")), hide_signatures: true, ..CALL },
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalLikeAnyArray => "$like_any_array" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { name: Some("like any unnest"), operator: true, no_match: NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST")), hide_signatures: true, ..CALL },
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalMakeArray => "$make_array" = Scalar { constant_expression: OptionArrayLiteralOnlyAndColumnDefault, safe: Unreachable, script_evaluation: Fold, wraps_array_result: true, },
    InternalMultiply => "$multiply" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("*"), operator: true, render: Render::Infix, ..CALL },
        signatures: &[
            sig!([req!(Int64), req!(Int64)] -> Int64),
            sig!([req!(Uint64), req!(Uint64)] -> Uint64),
            sig!([req!(Float64), req!(Float64)] -> Float64, FloatingPoint),
            sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Interval), req!(Int64)] -> Interval),
            sig!([req!(Int64), req!(Interval)] -> Interval),
        ],
    },
    InternalNot => "$not" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::PreUnary("NOT "), ..CALL },
        signatures: BOOL_TO_BOOL,
    },
    InternalNotEqual => "$not_equal" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("!="), operator: true, render: Render::Infix, no_match: NoMatch::Inline, hide_signatures: false },
        post: ArgumentCheck::Equality("Inequality"),
        collation: Operates,
        signatures: EQUALITY,
    },
    InternalNotLikeAll => "$not_like_all" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { operator: true, no_match: NoMatch::FirstAgainstTheRest(None), hide_signatures: true, ..CALL },
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalNotLikeAllArray => "$not_like_all_array" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { name: Some("not like all unnest"), operator: true, no_match: NoMatch::InlineOverAnArray(None), hide_signatures: true, ..CALL },
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalNotLikeAny => "$not_like_any" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { operator: true, no_match: NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME")), hide_signatures: true, ..CALL },
        collation: Operates,
        signatures: LIKE_EXPR_LIST,
    },
    InternalNotLikeAnyArray => "$not_like_any_array" = Operator {
        constant_expression: OptionStatementOrClause,
        safe: Unreachable, script_evaluation: Deferred,
        sql: Sql { name: Some("not like any unnest"), operator: true, no_match: NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST")), hide_signatures: true, ..CALL },
        collation: Operates,
        array_element_arguments: &[1],
        signatures: LIKE_EXPR_ARRAY,
    },
    InternalOr => "$or" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, render: Render::Infix, ..CALL },
        signatures: LOGICAL_VARIADIC,
    },
    InternalProtoMapAtKey => "$proto_map_at_key" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    InternalSafeArrayAtOffset => "$safe_array_at_offset" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("array[safe_offset()]"), ..CALL },
        array_element_arguments: &[0],
    },
    InternalSafeArrayAtOrdinal => "$safe_array_at_ordinal" = Scalar {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("array[safe_ordinal()]"), ..CALL },
        array_element_arguments: &[0],
    },
    InternalSafeProtoMapAtKey => "$safe_proto_map_at_key" = Scalar { constant_expression: NoOptionRefusal, safe: Unreachable, script_evaluation: Unsupported, },
    InternalSubscript => "$subscript" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { operator: true, no_match: NoMatch::Subscript, hide_signatures: true, ..CALL },
        signatures: &[
            sig!([req!(Json), req!(Int64)] -> Json),
            sig!([req!(Json), req!(String)] -> Json),
        ],
    },
    InternalSubtract => "$subtract" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("-"), operator: true, render: Render::Infix, ..CALL },
        signatures: &[
            sig!([req!(Int64), req!(Int64)] -> Int64),
            sig!([req!(Uint64), req!(Uint64)] -> Int64),
            sig!([req!(Numeric), req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric), req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Float64), req!(Float64)] -> Float64, FloatingPoint),
            sig!([req!(Date), req!(Int64)] -> Date),
            sig!([req!(Date), req!(Date)] -> Interval),
            sig!([req!(Timestamp), req!(Timestamp)] -> Interval),
            sig!([req!(Datetime), req!(Datetime)] -> Interval),
            sig!([req!(Time), req!(Time)] -> Interval),
            sig!([req!(Timestamp), req!(Interval)] -> Timestamp),
            sig!([req!(Date), req!(Interval)] -> Datetime),
            sig!([req!(Datetime), req!(Interval)] -> Datetime),
            sig!([req!(Interval), req!(Interval)] -> Interval),
        ],
    },
    InternalUnaryMinus => "$unary_minus" = Operator {
        constant_expression: NoOptionRefusal,
        safe: Unreachable, script_evaluation: Fold,
        sql: Sql { name: Some("-"), operator: true, render: Render::PreUnary("-"), ..CALL },
        coercible: false,
        signatures: &[
            sig!([req!(Int32)] -> Int32),
            sig!([req!(Int64)] -> Int64),
            sig!([req!(Float32)] -> Float32),
            sig!([req!(Float64)] -> Float64),
            sig!([req!(Numeric)] -> Numeric, Numeric),
            sig!([req!(BigNumeric)] -> BigNumeric, BigNumeric),
            sig!([req!(Interval)] -> Interval, Interval),
        ],
    },
}

const _: () = {
    let canonical = BuiltinFunction::BY_NAME;
    let mut at = 0;
    while at < canonical.len() {
        assert!(
            is_ascii_lowercase(canonical[at].name()),
            "builtin canonical names must be ASCII lowercase"
        );
        if at > 0 {
            assert!(
                str_lt(canonical[at - 1].name(), canonical[at].name()),
                "builtin canonical names must be sorted and duplicate-free"
            );
        }
        at += 1;
    }
    let functions = BuiltinFunction::ALL;
    let mut function_at = 0;
    while function_at < functions.len() {
        let aliases = functions[function_at].aliases();
        let mut alias_at = 0;
        while alias_at < aliases.len() {
            assert!(
                is_ascii_lowercase(aliases[alias_at]),
                "builtin aliases must be ASCII lowercase"
            );
            let mut earlier_function = 0;
            while earlier_function <= function_at {
                let earlier_aliases = functions[earlier_function].aliases();
                let earlier_len = if earlier_function == function_at {
                    alias_at
                } else {
                    earlier_aliases.len()
                };
                let mut earlier_alias = 0;
                while earlier_alias < earlier_len {
                    assert!(
                        !str_eq(aliases[alias_at], earlier_aliases[earlier_alias]),
                        "builtin aliases must be duplicate-free"
                    );
                    earlier_alias += 1;
                }
                earlier_function += 1;
            }
            let mut canonical_at = 0;
            while canonical_at < canonical.len() {
                assert!(
                    !str_eq(aliases[alias_at], canonical[canonical_at].name()),
                    "a builtin alias must not duplicate a canonical name"
                );
                canonical_at += 1;
            }
            alias_at += 1;
        }
        function_at += 1;
    }
};

impl BuiltinFunction {
    /// Finds the function a call names, ignoring case: a single-part name also matches
    /// aliases, a multi-part name such as `net.host` must match exactly. Internal
    /// functions are included.
    pub fn lookup(path: &[&str]) -> Option<Self> {
        if let [single] = path
            && !single.contains('.')
        {
            let lowered = crate::ascii::lower(single);
            let lowered = lowered.as_str();
            return Self::by_name_or_alias(lowered);
        }
        let mut dotted = String::new();
        for (at, segment) in path.iter().flat_map(|part| part.split('.')).enumerate() {
            if at > 0 {
                dotted.push('.');
            }
            dotted.push_str(segment);
        }
        dotted.make_ascii_lowercase();
        Self::by_name(&dotted)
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

    pub(in crate::analyzer) const fn over_refusal_follows_argument_resolution(self) -> bool {
        matches!(self, Self::Agg)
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

    /// Finds the callable function named `name` or an alias of it, ignoring case;
    /// internal functions are excluded.
    pub fn lookup_by_name_or_alias(name: &str) -> Option<Self> {
        let lowered = ascii::lower(name);
        let lowered = lowered.as_str();
        Self::by_name_or_alias(lowered).filter(|function| !function.is_internal())
    }

    fn resolvable(name: &str) -> Option<Self> {
        Self::by_name(name)
            .or_else(|| Self::lookup_by_name_or_alias(name))
            .filter(|function| function.is_resolvable())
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
        Self::resolvable(name).filter(|function| matches!(function.dispatch(), Dispatch::Scalar))
    }

    pub(super) fn aggregate_call(name: &str) -> Option<Self> {
        Self::resolvable(name).filter(|function| matches!(function.dispatch(), Dispatch::Aggregate))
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

#[cfg(test)]
mod tests {
    use super::BuiltinFunction;

    #[test]
    fn generated_name_tables_are_sorted_complete_and_identity_preserving() {
        assert_eq!(BuiltinFunction::BY_NAME.len(), BuiltinFunction::ALL.len());
        assert!(
            BuiltinFunction::BY_NAME
                .windows(2)
                .all(|pair| pair[0].name() < pair[1].name())
        );
        for &function in BuiltinFunction::ALL {
            assert_eq!(BuiltinFunction::by_name(function.name()), Some(function));
            assert_eq!(
                BuiltinFunction::by_name_or_alias(function.name()),
                Some(function)
            );
            for &alias in function.aliases() {
                assert_eq!(BuiltinFunction::by_name(alias), None);
                assert_eq!(BuiltinFunction::by_alias(alias), Some(function));
                assert_eq!(BuiltinFunction::by_name_or_alias(alias), Some(function));
                assert_eq!(
                    BuiltinFunction::lookup_by_name_or_alias(&alias.to_ascii_uppercase()),
                    Some(function)
                );
                assert_eq!(
                    function.name(),
                    BuiltinFunction::by_alias(alias).unwrap().name()
                );
            }
        }
    }

    #[test]
    fn canonical_internal_names_remain_private_to_canonical_lookup() {
        let internal = BuiltinFunction::ALL
            .iter()
            .copied()
            .find(|function| function.is_internal())
            .unwrap();
        assert_eq!(BuiltinFunction::by_name(internal.name()), Some(internal));
        assert_eq!(
            BuiltinFunction::lookup_by_name_or_alias(internal.name()),
            None
        );
    }
}
