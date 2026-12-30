use crate::ascii::AsciiCase as _;
use crate::bigquery::option_setting::OptionConstantExpressionSupport::{self, *};
use crate::function::{FunctionKind, WindowOrdering, WindowSupport};
use crate::lexer::keyword::str_lt;

use super::argument_check::{self as check, ArgumentCheck, DatePartUse::*};
use super::argument_type::BuiltinArgumentType;
use super::collation::CollationUse::{self, *};
use super::constraint::{ArgConstraint, ArgForm};
use super::signature::{
    BIGQUERY_CALL, CALL, DIFFERENTIAL_PRIVACY, DREMEL_CALL, DefaultArgument, INFIX, NoMatch,
    OPERATOR, Param, Render, Signature, SpecialArgument, Sql, named_opt, opt, pos_named,
    pos_or_named, rep, req, signatures,
};
use super::{ai, ml};
use crate::analyzer::types::{supports_equality, supports_grouping, supports_ordering};
use NullForNull::{Known, KnownByOwnName, KnownOverJson, Unknown};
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
}

/// How a script's dry run treats a call in an expression it evaluates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptEvaluation {
    Fold,
    Deferred,
    Unsupported,
}

/// Which calls BigQuery's planner knows to be NULL where an argument is, measured for each function
/// by the columns that a query under an outer join is billed for. It is not what the function
/// computes: `POW` is NULL for a NULL too, and the planner makes no use of that.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NullForNull {
    /// None that is known of.
    Unknown,
    Known,
    /// Those by the function's own name, not by an alias.
    KnownByOwnName,
    /// Those whose first argument is a JSON.
    KnownOverJson,
}

/// What the registry records about a builtin; a row names the kind of function it starts from,
/// lists the signatures and gives the fields that differ.
pub(crate) struct Builtin {
    name: &'static str,
    dispatch: Dispatch,
    pub(crate) aliases: &'static [&'static str],
    pub(super) signatures: &'static [Signature],
    /// How many signatures at the end only the message for a call that matches none lists.
    unmatched_signatures: u8,
    /// `None` for [`CALL`].
    sql: Option<&'static Sql>,
    pub(crate) constant_expression: OptionConstantExpressionSupport,
    /// Whether a column's `DEFAULT` expression may call the function.
    pub(crate) column_default: bool,
    safe: SafeErrorMode,
    /// `None` when `dispatch` and `constant_expression` decide it.
    script_evaluation: Option<ScriptEvaluation>,
    window: Option<WindowSupport>,
    pub(crate) distinct: bool,
    order_by_arguments: bool,
    pub(crate) having_modifier: bool,
    /// Whether the aggregate's arguments may end with `WHERE` or `GROUP BY`.
    pub(crate) clause_modifiers: bool,
    /// Checks the arguments before a signature is matched.
    pub(super) argument_check: Option<ArgumentCheck>,
    /// Checks the coerced arguments after their parameters' constraints.
    pub(super) coerced_argument_check: Option<ArgumentCheck>,
    pub(super) collation: CollationUse,
    volatile: bool,
    null_for_null: NullForNull,
    /// Whether "Did you mean" of a query may name the function; it never names an internal one.
    pub(super) suggestible: bool,
}

impl Builtin {
    const SCALAR: Self = Builtin {
        name: "",
        dispatch: Dispatch::Scalar,
        aliases: &[],
        signatures: &[],
        unmatched_signatures: 0,
        sql: None,
        constant_expression: Evaluated,
        column_default: false,
        safe: SafeErrorMode::RejectedAfterResolution,
        script_evaluation: None,
        window: None,
        distinct: true,
        order_by_arguments: false,
        having_modifier: true,
        clause_modifiers: true,
        argument_check: None,
        coerced_argument_check: None,
        collation: Propagates,
        volatile: false,
        null_for_null: Unknown,
        suggestible: true,
    };

    const SAFE_SCALAR: Self = Builtin {
        safe: Allowed,
        ..Self::SCALAR
    };

    /// A scalar function that no constant expression may call.
    const RUNTIME_SCALAR: Self = Builtin {
        constant_expression: Rejected,
        ..Self::SCALAR
    };

    const SAFE_RUNTIME_SCALAR: Self = Builtin {
        safe: Allowed,
        ..Self::RUNTIME_SCALAR
    };

    /// A scalar function another service answers.
    const REMOTE_SCALAR: Self = Builtin {
        constant_expression: Unavailable,
        sql: Some(&BIGQUERY_CALL),
        ..Self::SCALAR
    };

    /// A scalar function that takes no `SAFE.`, and that a script's dry run cannot evaluate.
    const QUERY_SCALAR: Self = Builtin {
        safe: RejectedByResolver,
        script_evaluation: Some(Unsupported),
        ..Self::SCALAR
    };

    const GRAPH_SCALAR: Self = Builtin {
        suggestible: false,
        ..Self::QUERY_SCALAR
    };

    const AGGREGATE: Self = Builtin {
        dispatch: Dispatch::Aggregate,
        window: Some(AGGREGATE_WINDOW),
        ..Self::SCALAR
    };

    /// An aggregate that takes neither a modifier nor an `OVER` clause.
    const PLAIN_AGGREGATE: Self = Builtin {
        safe: RejectedByResolver,
        window: None,
        distinct: false,
        having_modifier: false,
        clause_modifiers: false,
        ..Self::AGGREGATE
    };

    /// An aggregate of a differential privacy query.
    const PRIVATE_AGGREGATE: Self = Builtin {
        window: None,
        distinct: false,
        having_modifier: false,
        volatile: true,
        ..Self::AGGREGATE
    };

    const ANALYTIC: Self = Builtin {
        dispatch: Dispatch::AnalyticOnly,
        ..Self::SCALAR
    };

    const ML_ANALYTIC: Self = Builtin {
        constant_expression: Unavailable,
        sql: Some(&BIGQUERY_CALL),
        window: Some(EMPTY_WINDOW),
        ..Self::ANALYTIC
    };

    const OPERATOR: Self = Builtin {
        dispatch: Dispatch::Operator,
        ..Self::SCALAR
    };

    const COMPARISON: Self = Builtin {
        collation: Operates,
        ..Self::OPERATOR
    };
}

macro_rules! builtin_functions {
    ($($variant:ident => $name:literal $(| $alias:literal)* =
        $base:ident($($signatures:tt)*) $({ $($field:ident: $value:expr),* $(,)? })?
    ),+ $(,)?) => {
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
            name: $name,
            aliases: &[$($alias),*],
            signatures: const { signatures!($($signatures)*) },
            $($($field: const { $value },)*)?
            ..Builtin::$base
        }),+];
    };
}

/// A name a function has: its own for `alias` 0, or else the alias before that index.
#[derive(Clone, Copy)]
struct Name {
    function: BuiltinFunction,
    alias: u8,
}

impl Name {
    const fn text(self) -> &'static str {
        match self.alias {
            0 => self.function.name(),
            alias => self.function.aliases()[alias as usize - 1],
        }
    }
}

/// Shorter names come first, so that a search compares few texts.
const fn sorts_before(name: &str, other: &str) -> bool {
    name.len() < other.len() || name.len() == other.len() && str_lt(name, other)
}

const NAME_COUNT: usize = {
    let (mut count, mut at) = (0, 0);
    while at < BuiltinFunction::ALL.len() {
        count += 1 + BuiltinFunction::ALL[at].aliases().len();
        at += 1;
    }
    count
};

/// Every name and alias, in the order of [`sorts_before`].
static NAMES: [Name; NAME_COUNT] = {
    let mut name = Name {
        function: BuiltinFunction::ALL[0],
        alias: 0,
    };
    let mut names = [name; NAME_COUNT];
    // The compiler takes long to read a variant of an enum with many.
    let mut texts = [""; NAME_COUNT];
    let (mut count, mut at) = (0, 0);
    while at < BuiltinFunction::ALL.len() {
        name.function = BuiltinFunction::ALL[at];
        name.alias = 0;
        while name.alias as usize <= name.function.aliases().len() {
            let text = name.text();
            let mut insertion = count;
            while insertion > 0 && sorts_before(text, texts[insertion - 1]) {
                names[insertion] = names[insertion - 1];
                texts[insertion] = texts[insertion - 1];
                insertion -= 1;
            }
            names[insertion] = name;
            texts[insertion] = text;
            count += 1;
            name.alias += 1;
        }
        at += 1;
    }
    names
};

const _: () = {
    let mut at = 0;
    while at < NAMES.len() {
        let name = NAMES[at].text().as_bytes();
        let mut byte = 0;
        while byte < name.len() {
            assert!(name[byte].is_ascii() && !name[byte].is_ascii_uppercase());
            byte += 1;
        }
        assert!(
            at == 0 || sorts_before(NAMES[at - 1].text(), NAMES[at].text()),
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
            Dispatch::Aggregate => FunctionKind::Aggregate,
            Dispatch::AnalyticOnly => FunctionKind::Analytic,
        }
    }

    /// The upper-case name error messages use, such as `COUNT`; an internal
    /// function uses its SQL spelling, such as `+` or `CASE`.
    pub fn sql_name(self) -> String {
        self.sql().sql_name(self.name())
    }

    /// [`Self::sql_name`] for a call that names the function `source_name`, perhaps an alias.
    pub(crate) fn sql_name_as(self, source_name: &str) -> String {
        self.sql().sql_name(source_name)
    }

    /// The `OVER` clause the function accepts; `None` if it cannot be called
    /// as a window function.
    pub const fn window(self) -> Option<WindowSupport> {
        self.definition().window
    }

    /// Whether the aggregate, inside `MATCH_RECOGNIZE`, orders its input by match row number.
    pub(crate) fn orders_by_match_row_number(self) -> bool {
        matches!(self, Self::First | Self::Last)
    }

    /// Whether the aggregate accepts `ORDER BY` and `LIMIT` inside its
    /// argument list, as `ARRAY_AGG` and `STRING_AGG` do.
    pub const fn supports_order_by_arguments(self) -> bool {
        self.definition().order_by_arguments
    }

    /// Whether BigQuery accepts the function with a `SAFE.` prefix.
    pub const fn supports_safe_prefix(self) -> bool {
        matches!(self.definition().safe, Allowed)
    }

    /// Whether GoogleSQL accepts the function with a `SAFE.` prefix; BigQuery then rejects some.
    pub(crate) const fn supports_safe_error_mode(self) -> bool {
        !matches!(self.definition().safe, RejectedByResolver)
    }

    /// Whether the function can return a different result for the same
    /// arguments, such as `RAND` or `CURRENT_TIMESTAMP`.
    pub const fn is_volatile(self) -> bool {
        self.definition().volatile
    }

    pub(crate) const fn null_for_null(self) -> NullForNull {
        self.definition().null_for_null
    }

    pub(crate) const fn dispatch(self) -> Dispatch {
        self.definition().dispatch
    }

    pub(super) const fn signatures(self) -> &'static [Signature] {
        let definition = self.definition();
        let matched = definition.signatures.len() - definition.unmatched_signatures as usize;
        definition.signatures.split_at(matched).0
    }

    /// The argument that is not an expression, and its position.
    pub(crate) fn special_argument(self) -> Option<(usize, SpecialArgument)> {
        self.signatures().first()?.special_argument()
    }

    pub(super) const fn sql(self) -> &'static Sql {
        match self.definition().sql {
            Some(sql) => sql,
            None => &CALL,
        }
    }

    /// Whether errors print the function's name after the name of a group.
    pub(crate) const fn has_sql_group(self) -> bool {
        self.sql().group.is_some()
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

    /// The other names a call can use for the function, such as `ceiling` for `ceil`.
    pub const fn aliases(self) -> &'static [&'static str] {
        self.definition().aliases
    }

    /// The index of `name`, in any case, in [`aliases`](Self::aliases).
    pub(crate) fn alias_index(self, name: &str) -> Option<u8> {
        let aliases = self.aliases().iter();
        aliases
            .zip(0..)
            .find_map(|(alias, at)| alias.eq_ignore_ascii_case(name).then_some(at))
    }

    /// Finds the function a call of `path` names, by its name or an alias of it in any case.
    /// An internal function has no such name.
    pub fn lookup(path: &[&str]) -> Option<Self> {
        let name = match path {
            [name] => name.to_lower(),
            _ => path.join(".").to_lower(),
        };
        let by_length = |a: &str, b: &str| a.len().cmp(&b.len()).then_with(|| a.cmp(b));
        let at = NAMES.binary_search_by(|registered| by_length(registered.text(), &name));
        Some(NAMES[at.ok()?].function).filter(|function| !function.is_internal())
    }

    pub(crate) const fn registered_name(self) -> &'static str {
        match self {
            Self::Agg => "AGG",
            _ => self.name(),
        }
    }

    pub(crate) fn null_handling_error_name(self, written: &str) -> String {
        match self {
            Self::Agg | Self::AiAgg => self.registered_name().to_owned(),
            _ => crate::function::bare_function_name(written).to_ascii_lowercase(),
        }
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

    /// Whether an expression that BigQuery evaluates before it analyzes the statement finds the
    /// function.
    pub(crate) const fn is_found_before_analysis(self) -> bool {
        !matches!(self.definition().constant_expression, Unavailable)
    }
}

const NON_NULL: ArgConstraint = ArgConstraint::new(ArgForm::Any).non_null();
const KLL_QUANTILE_COUNT: ArgConstraint = NON_NULL.at_least(1);
const KLL_PHI: ArgConstraint = NON_NULL.at_least(0).at_most(1);

const SUPPORTS_EQUALITY: ArgConstraint =
    ArgConstraint::new(ArgForm::Supporting("equality", supports_equality));
const SUPPORTS_ORDERING: ArgConstraint =
    ArgConstraint::new(ArgForm::Supporting("ordering", supports_ordering));
const SUPPORTS_GROUPING: ArgConstraint =
    ArgConstraint::new(ArgForm::Supporting("grouping", supports_grouping));

const ANALYSIS_TIME_CONSTANT: ArgConstraint = ArgConstraint::new(ArgForm::AnalysisTimeConstant);
const CONSTANT_EXPRESSION: ArgConstraint = ArgConstraint::new(ArgForm::ConstantExpression);
const NON_NULL_CONSTANT_EXPRESSION: ArgConstraint = CONSTANT_EXPRESSION.non_null();

const LITERAL_OR_PARAMETER: ArgConstraint = ArgConstraint::new(ArgForm::LiteralOrParameter);
const NON_NULL_LITERAL: ArgConstraint = LITERAL_OR_PARAMETER.non_null();
const NON_NEGATIVE_LITERAL: ArgConstraint = NON_NULL_LITERAL.at_least(0);
const POSITIVE_LITERAL: ArgConstraint = NON_NULL_LITERAL.at_least(1);
const PERCENTILE: ArgConstraint = NON_NULL_LITERAL.at_least(0).at_most(1);
const HLL_PRECISION: ArgConstraint = NON_NULL_LITERAL.at_least(10).at_most(24);
const ML_QUANTILE_BUCKET_COUNT: ArgConstraint = NON_NULL_LITERAL.at_least(2).at_most(10_000);
const ML_EXPANSION_DEGREE: ArgConstraint = NON_NULL_LITERAL.at_least(2).at_most(4);
/// How many values an encoder of BigQuery ML keeps.
const VOCABULARY_SIZE: ArgConstraint = POSITIVE_LITERAL.at_most(1_048_576);

const UNORDERED_WINDOW: WindowSupport = WindowSupport {
    partitioning: true,
    ordering: WindowOrdering::Unsupported,
    framing: false,
    null_handling: false,
};

const EMPTY_WINDOW: WindowSupport = WindowSupport {
    partitioning: false,
    ..UNORDERED_WINDOW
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
    framing: true,
    null_handling: true,
    ..ORDERED_WINDOW
};

const AGGREGATE_WINDOW: WindowSupport = WindowSupport {
    framing: true,
    ..OPTIONALLY_ORDERED_WINDOW
};

const ENCRYPT: &[Signature] = signatures!(
    [Bytes, String, String] -> Bytes;
    [Bytes, Bytes, Bytes] -> Bytes;
    [StructKeysetChain, String, String] -> Bytes;
    [StructKeysetChain, Bytes, Bytes] -> Bytes
);

const DECRYPT_STRING: &[Signature] = signatures!(
    [Bytes, Bytes, String] -> String;
    [StructKeysetChain, Bytes, String] -> String
);

const DECRYPT_BYTES: &[Signature] = signatures!(
    [Bytes, Bytes, Bytes] -> Bytes;
    [StructKeysetChain, Bytes, Bytes] -> Bytes
);

/// The type of key that takes metadata.
pub(crate) const FPE_KEY_TYPE: &str = "FPE_FF1";
const ROTATED_KEY_TYPES: &[&str] = &["AEAD_AES_GCM_256", "DETERMINISTIC_AEAD_AES_SIV_CMAC_256"];
const NEW_KEY_TYPES: &[&str] = &[
    "AEAD_AES_GCM_256",
    "DETERMINISTIC_AEAD_AES_SIV_CMAC_256",
    FPE_KEY_TYPE,
];

const FPE: &[Signature] = signatures!(
    [Bytes, ArrayInt64, opt(Bytes)] -> ArrayInt64;
    [StructKeysetChain, ArrayInt64, opt(Bytes)] -> ArrayInt64
);

const DLP_CRYPT: &[Signature] = signatures!([
        StructDlpKeyChain,
        req(String).constrained(&NON_NULL),
        req(String).constrained(&NON_NULL),
        opt(String),
    ] -> String);

const AI_GENERATE_SCALAR: &[Param] = &[
    pos_or_named(BuiltinArgumentType::Arbitrary, "prompt").required(),
    named_literal(BuiltinArgumentType::String, "connection_id"),
    named_literal(BuiltinArgumentType::String, "endpoint"),
    named_literal(BuiltinArgumentType::Json, "model_params"),
    named_literal(BuiltinArgumentType::String, "request_type"),
];

const DECIMAL_UNARY: &[Signature] = signatures!(
    [Float64] -> Float64;
    [Numeric] -> Numeric, Numeric;
    [BigNumeric] -> BigNumeric, BigNumeric
);

const TRIM_LIKE: &[Signature] = signatures!(
    [String, opt(String)] -> String;
    [Bytes, Bytes] -> Bytes
);

const PAD: &[Signature] = signatures!(
    [String, Int64, opt(String)] -> String;
    [Bytes, Int64, opt(Bytes)] -> Bytes
);

const VALUE_AND_COUNT: &[Signature] = signatures!(
    [String, Int64] -> String;
    [Bytes, Int64] -> Bytes
);

const DIGEST: &[Signature] = signatures!([Bytes] -> Bytes; [String] -> Bytes);

const DIV_MOD: &[Signature] = signatures!(
    [Int64, Int64] -> Int64;
    [Numeric, Numeric] -> Numeric, Numeric;
    [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric
);

const BY_EXTREME: &[Signature] =
    signatures!([Any1, req(Any2).constrained(&SUPPORTS_ORDERING)] -> Any1);

const BIVARIATE_STATISTIC: &[Signature] = signatures!(
    [Numeric, Numeric] -> Float64, Numeric;
    [BigNumeric, BigNumeric] -> Float64, BigNumeric;
    [Float64, Float64] -> Float64
);

const UNARY_STATISTIC: &[Signature] = signatures!(
    [Numeric] -> Float64, Numeric;
    [BigNumeric] -> Float64, BigNumeric;
    [Float64] -> Float64
);

const DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW: &[Signature] = signatures!(
    [Float64, named_literal(StructFloat64Pair, "contribution_bounds_per_row")] -> Float64
);

/// An optional parameter a call gives by name only, as a literal or a query parameter.
const fn named_literal(ty: BuiltinArgumentType, name: &'static str) -> Param {
    named_opt(ty, name).constrained(&LITERAL_OR_PARAMETER)
}

/// A [`named_literal`] parameter that is `FALSE` by default.
const fn flag(name: &'static str) -> Param {
    named_literal(BuiltinArgumentType::Bool, name).default(&DefaultArgument::Bool(false))
}

const fn report_format() -> Param {
    named_opt(BuiltinArgumentType::String, "report_format").required()
}

const BITWISE_BINARY: &[Signature] = signatures!(
    [Int64, Int64] -> Int64;
    [Bytes, Bytes] -> Bytes
);

const BITWISE_SHIFT: &[Signature] = signatures!([Int64, Int64] -> Int64; [Bytes, Int64] -> Bytes);

const LIKE_EXPR_LIST: &[Signature] = signatures!(
    [String, rep(String)] -> Bool;
    [Bytes, rep(Bytes)] -> Bool
);

const LIKE_EXPR_ARRAY: &[Signature] = signatures!(
    [String, ArrayString] -> Bool;
    [Bytes, ArrayBytes] -> Bool
);

const ARRAY_SEARCH_PAIR_TO_BOOL: &[Signature] = signatures!(
    [pos_named(ArrayAny1, "array_to_search"), pos_named(ArrayAny1, "search_values")] -> Bool
);

const BITWISE_AGGREGATE: &[Signature] = signatures!(
    [Int64] -> Int64;
    [Bytes, named_opt(BitwiseAggMode, "mode")] -> Bytes
);
const TEXT_TO_INT64: &[Signature] = signatures!([String] -> Int64; [Bytes] -> Int64);

const VECTOR_DISTANCE: &[Signature] = signatures!(
    [ArrayFloat64, ArrayFloat64] -> Float64;
    [ArraySparseInt64, ArraySparseInt64] -> Float64;
    [ArraySparseString, ArraySparseString] -> Float64
);

const TEMPORAL_SHIFT_DATE_FIRST: &[Signature] = signatures!(
    [Date, Int64, DatePart] -> Date;
    [Datetime, Int64, DatePart] -> Datetime, NoStringCoercion;
    [Timestamp, Int64, DatePart] -> Timestamp, NoStringCoercion
);

const TEMPORAL_SHIFT_DATETIME_FIRST: &[Signature] = signatures!(
    [Datetime, Int64, DatePart] -> Datetime;
    [Timestamp, Int64, DatePart] -> Timestamp, NoStringCoercion
);

const TEXT_PAIR_TO_BOOL: &[Signature] = signatures!(
    [String, String] -> Bool;
    [Bytes, Bytes] -> Bool
);

const LITERAL_OR_PARAMETER_INT64_TO_BOOL: &[Signature] =
    signatures!([req(Int64).constrained(&LITERAL_OR_PARAMETER)] -> Bool);

const JSON_PATH_TO_SAME_TYPE: &[Signature] = signatures!(
    [String, req(String).constrained(&CONSTANT_EXPRESSION)] -> String;
    [Json, req(String).constrained(&CONSTANT_EXPRESSION)] -> Json
);

const JSON_PATH_TO_SAME_TYPE_ARRAY: &[Signature] = signatures!(
    [String, opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString;
    [Json, opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayJson
);

const JSON_PATH_TO_STRING: &[Signature] = signatures!(
    [String, opt(String).constrained(&CONSTANT_EXPRESSION)] -> String;
    [Json, opt(String).constrained(&CONSTANT_EXPRESSION)] -> String
);

const JSON_PATH_TO_STRING_ARRAY: &[Signature] = signatures!(
    [String, opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString;
    [Json, opt(String).constrained(&CONSTANT_EXPRESSION)] -> ArrayString
);

const OFFSET: &[Signature] = signatures!([Any1, opt(Int64).constrained(&NON_NULL_LITERAL)] -> Any1);

const OFFSET_WITH_DEFAULT: &[Signature] =
    signatures!([Any1, opt(Int64).constrained(&NON_NULL_LITERAL), opt(Any1)] -> Any1);

const TEXT_TO_SAME_TYPE: &[Signature] = signatures!([String] -> String; [Bytes] -> Bytes);

const DECIMAL_BINARY: &[Signature] = signatures!(
    [Float64, Float64] -> Float64;
    [Numeric, Numeric] -> Numeric, Numeric;
    [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric
);

const TEXT_TRIPLE_TO_SAME_TYPE: &[Signature] = signatures!(
    [String, String, String] -> String;
    [Bytes, Bytes, Bytes] -> Bytes
);

const ARITHMETIC_BINARY: &[Signature] = signatures!(
    [Int64, Int64] -> Int64;
    [Float64, Float64] -> Float64, FloatingPoint;
    [Numeric, Numeric] -> Numeric, Numeric;
    [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric
);

const TEMPORAL_SHIFT_TIMESTAMP_FIRST: &[Signature] = signatures!(
    [Timestamp, Int64, DatePart] -> Timestamp;
    [Datetime, Int64, DatePart] -> Datetime, NoStringCoercion
);

const GEOGRAPHY_PAIR_MEASURE: &[Signature] =
    signatures!([Geography, Geography, opt(Bool)] -> Float64);

const GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY: &[Signature] = signatures!(
    [Geography, Geography] -> Geography;
    [ArrayGeography] -> Geography
);

const INT64_OR_TIMESTAMP_TO_TIMESTAMP: &[Signature] = signatures!(
    [Int64] -> Timestamp;
    [Timestamp] -> Timestamp, NoStringLiterals
);

const ML_TERM_COUNTS: &[Param] = &[
    req(BuiltinArgumentType::ArrayString),
    pos_or_named(BuiltinArgumentType::Int64, "top_k").constrained(&VOCABULARY_SIZE),
    pos_or_named(BuiltinArgumentType::Int64, "frequency_threshold")
        .constrained(&NON_NEGATIVE_LITERAL),
];

const ML_ARRAY_ENCODER: &[Signature] = signatures!([
    ArrayString,
    opt(Int64).constrained(&VOCABULARY_SIZE),
    opt(Int64).constrained(&NON_NEGATIVE_LITERAL),
] -> MlSparse);

const ML_STRUCT_EXPANSION: &[Signature] =
    signatures!([StructAny, opt(Int64).constrained(&ML_EXPANSION_DEGREE)] -> MlExpansion);

builtin_functions! {
    Abs => "abs" = SAFE_SCALAR(
        [Int64] -> Int64;
        [Float64] -> Float64;
        [Numeric] -> Numeric;
        [BigNumeric] -> BigNumeric
    ) { null_for_null: Known },
    Acos => "acos" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Acosh => "acosh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Agg => "agg" = PLAIN_AGGREGATE([MeasureAny1] -> Any1) { suggestible: false },
    AllDifferent => "all_different" = GRAPH_SCALAR([rep(GraphElement)] -> Bool) {
        argument_check: Some(|call| check::minimum_arguments(call, 2)),
    },
    AnyValue => "any_value" = AGGREGATE([Any1] -> Any1),
    ApproxCountDistinct => "approx_count_distinct" = AGGREGATE(
        [req(Any1).constrained(&SUPPORTS_GROUPING)] -> Int64
    ) { collation: Operates },
    ApproxQuantiles => "approx_quantiles" = AGGREGATE([
        req(Any1).constrained(&SUPPORTS_ORDERING),
        req(Int64).constrained(&POSITIVE_LITERAL),
    ] -> ArrayAny1) {
        window: Some(WindowSupport { null_handling: true, ..AGGREGATE_WINDOW }),
        collation: Rejects,
    },
    ApproxTopCount => "approx_top_count" = AGGREGATE([
        req(Any1).constrained(&SUPPORTS_GROUPING),
        req(Int64).constrained(&POSITIVE_LITERAL),
    ] -> TopCounts) { collation: Rejects },
    ApproxTopSum => "approx_top_sum" = AGGREGATE(
        [
            req(Any1).constrained(&SUPPORTS_GROUPING),
            Int64,
            req(Int64).constrained(&POSITIVE_LITERAL),
        ] -> TopSums;
        [
            req(Any1).constrained(&SUPPORTS_GROUPING),
            Float64,
            req(Int64).constrained(&POSITIVE_LITERAL),
        ] -> TopSums;
        [
            req(Any1).constrained(&SUPPORTS_GROUPING),
            Numeric,
            req(Int64).constrained(&POSITIVE_LITERAL),
        ] -> TopSums, Numeric;
        [
            req(Any1).constrained(&SUPPORTS_GROUPING),
            BigNumeric,
            req(Int64).constrained(&POSITIVE_LITERAL),
        ] -> TopSums, BigNumeric
    ) { collation: Rejects },
    ArrayAgg => "array_agg" = AGGREGATE([Any1] -> ArrayAny1) {
        window: Some(WindowSupport { null_handling: true, ..AGGREGATE_WINDOW }),
        order_by_arguments: true,
        argument_check: Some(check::array_agg),
    },
    ArrayConcat => "array_concat" = SCALAR([ArrayAny1, rep(ArrayAny1)] -> ArrayAny1) {
        argument_check: Some(check::array_concat),
    },
    ArrayConcatAgg => "array_concat_agg" = AGGREGATE([ArrayAny1] -> ArrayAny1) {
        order_by_arguments: true,
        argument_check: Some(check::array_concat),
    },
    ArrayFirst => "array_first" = SCALAR([pos_named(ArrayAny1, "input_array")] -> Any1) {
        constant_expression: RequestStatementOrClause,
        null_for_null: Known,
    },
    ArrayFirstN => "array_first_n" = SCALAR([ArrayAny1, Int64] -> ArrayAny1) {
        constant_expression: RequestStatementOrClause,
        suggestible: false,
    },
    ArrayIncludes => "array_includes" = QUERY_SCALAR(
        [pos_named(ArrayAny1, "array_to_search"), pos_named(Any1, "search_value")] -> Bool;
        [pos_named(ArrayAny1, "array_to_search"), pos_named(LambdaAny1ToBool, "condition")] -> Bool
    ) {
        constant_expression: RequestStatementOrClause,
        coerced_argument_check: Some(check::array_element_equality),
        collation: Operates,
    },
    ArrayIncludesAll => "array_includes_all" = QUERY_SCALAR(ARRAY_SEARCH_PAIR_TO_BOOL) {
        constant_expression: RejectedOrRequestStatementOrClause,
        coerced_argument_check: Some(check::array_element_equality),
        collation: Operates,
    },
    ArrayIncludesAny => "array_includes_any" = QUERY_SCALAR(ARRAY_SEARCH_PAIR_TO_BOOL) {
        constant_expression: RejectedOrRequestStatementOrClause,
        coerced_argument_check: Some(check::array_element_equality),
        collation: Operates,
    },
    ArrayIsDistinct => "array_is_distinct" = SCALAR([ArrayAny1] -> Bool) {
        argument_check: Some(check::array_is_distinct),
    },
    ArrayLast => "array_last" = SCALAR([pos_named(ArrayAny1, "input_array")] -> Any1) {
        constant_expression: RequestStatementOrClause,
        null_for_null: Known,
    },
    ArrayLength => "array_length" = SCALAR([ArrayAny1] -> Int64) { null_for_null: Known },
    ArrayReverse => "array_reverse" = SCALAR([ArrayAny1] -> ArrayAny1) { null_for_null: Known },
    ArraySlice => "array_slice" = SCALAR([
        pos_named(ArrayAny1, "array_to_slice"),
        pos_named(Int64, "start_offset"),
        pos_named(Int64, "end_offset"),
    ] -> ArrayAny1) { constant_expression: RequestStatementOrClause },
    ArrayToString => "array_to_string" = RUNTIME_SCALAR(
        [ArrayString, String, opt(String)] -> String;
        [ArrayBytes, Bytes, opt(Bytes)] -> Bytes
    ),
    ArrayTransform => "array_transform" = QUERY_SCALAR([ArrayAny1, LambdaAny1ToAny2] -> ArrayAny2),
    Ascii => "ascii" = SAFE_SCALAR(TEXT_TO_INT64) { null_for_null: Known },
    Asin => "asin" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Asinh => "asinh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Atan => "atan" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Atan2 => "atan2" = SAFE_SCALAR([Float64, Float64] -> Float64),
    Atanh => "atanh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Avg => "avg" = AGGREGATE(
        [Int64] -> Float64;
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric;
        [Interval] -> Interval
    ),
    BagOfWords => "bag_of_words" = REMOTE_SCALAR([ArrayString] -> ArrayTermCount),
    BitAnd => "bit_and" = AGGREGATE(BITWISE_AGGREGATE),
    BitCount => "bit_count" = SCALAR([Int64] -> Int64; [Bytes] -> Int64),
    BitOr => "bit_or" = AGGREGATE(BITWISE_AGGREGATE),
    BitXor => "bit_xor" = AGGREGATE(BITWISE_AGGREGATE),
    Bool => "bool" = SAFE_SCALAR([Json] -> Bool) { null_for_null: Known },
    ByteLength => "byte_length" | "octet_length" = SCALAR(TEXT_TO_INT64) {
        null_for_null: KnownByOwnName,
    },
    Cbrt => "cbrt" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    Ceil => "ceil" | "ceiling" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    CharLength => "char_length" | "character_length" = SCALAR([String] -> Int64) {
        null_for_null: KnownByOwnName,
    },
    Chr => "chr" = SAFE_SCALAR([Int64] -> String) { null_for_null: Known },
    Classifier => "classifier" = QUERY_SCALAR([] -> String),
    Coalesce => "coalesce" = SCALAR([rep(Any1)] -> Any1),
    CodePointsToBytes => "code_points_to_bytes" = SAFE_SCALAR([ArrayInt64] -> Bytes) {
        null_for_null: Known,
    },
    CodePointsToString => "code_points_to_string" = SAFE_SCALAR([ArrayInt64] -> String) {
        null_for_null: Known,
    },
    Collate => "collate" = SAFE_SCALAR([String, String] -> String) {
        argument_check: Some(check::collate),
        collation: Names,
        suggestible: false,
        null_for_null: Known,
    },
    Concat => "concat" = SAFE_SCALAR(
        [req(String).concat_coercible(), rep(String).concat_coercible()] -> String;
        [Bytes, rep(Bytes)] -> Bytes
    ) { null_for_null: Known },
    ContainsSubstr => "contains_substr" = REMOTE_SCALAR([
        Arbitrary,
        req(String).constrained(&CONSTANT_EXPRESSION),
        named_opt(String, "json_scope").default(&DefaultArgument::String("JSON_VALUES")),
    ] -> Bool) { sql: Some(&DREMEL_CALL) },
    Corr => "corr" = AGGREGATE(BIVARIATE_STATISTIC),
    Cos => "cos" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Cosh => "cosh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    CosineDistance => "cosine_distance" = SCALAR(VECTOR_DISTANCE),
    Cot => "cot" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Coth => "coth" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Count => "count" = AGGREGATE([Any1] -> Int64),
    Countif => "countif" = AGGREGATE([Bool] -> Int64),
    CovarPop => "covar_pop" = AGGREGATE(BIVARIATE_STATISTIC),
    CovarSamp => "covar_samp" = AGGREGATE(BIVARIATE_STATISTIC),
    Csc => "csc" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Csch => "csch" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    CumeDist => "cume_dist" = ANALYTIC([] -> Float64) { window: Some(ORDERED_WINDOW) },
    CurrentDate => "current_date" = SCALAR([opt(String)] -> Date) { column_default: true },
    CurrentDatetime => "current_datetime" = SCALAR([opt(String)] -> Datetime) {
        column_default: true,
    },
    CurrentTime => "current_time" = SCALAR([opt(String)] -> Time) { column_default: true },
    CurrentTimestamp => "current_timestamp" = SCALAR([] -> Timestamp) { column_default: true },
    Date => "date" = SAFE_SCALAR(
        [Timestamp, opt(String)] -> Date;
        [Datetime] -> Date;
        [Int64, Int64, Int64] -> Date;
        [Date] -> Date, NoStringLiterals;
        [String] -> Date, NoStringLiterals
    ) { null_for_null: Known },
    DateAdd => "date_add" = SAFE_SCALAR(TEMPORAL_SHIFT_DATE_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    DateBucket => "date_bucket" = SAFE_SCALAR(
        [Date, Interval, opt(Date)] -> Date;
        [Datetime, Interval, opt(Datetime)] -> Datetime, NoStringCoercion;
        [Timestamp, Interval, opt(Timestamp)] -> Timestamp, NoStringCoercion
    ),
    DateDiff => "date_diff" = SAFE_SCALAR(
        [Date, Date, DatePart] -> Int64;
        [Datetime, Datetime, DatePart] -> Int64, NoStringCoercion;
        [Timestamp, Timestamp, DatePart] -> Int64, NoStringCoercion
    ) {
        argument_check: Some(|call| check::date_part(call, Difference)),
        null_for_null: Known,
    },
    DateFromUnixDate => "date_from_unix_date" = SAFE_SCALAR([Int64] -> Date) {
        null_for_null: Known,
    },
    DateSub => "date_sub" = SAFE_SCALAR(TEMPORAL_SHIFT_DATE_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    DateTrunc => "date_trunc" = SAFE_SCALAR(
        [Date, DatePart] -> Date;
        [Datetime, DatePart] -> Datetime, NoStringCoercion;
        [Timestamp, DatePart, opt(String)] -> Timestamp, NoStringCoercion
    ) {
        argument_check: Some(|call| check::date_part(call, Truncate)),
        null_for_null: Known,
    },
    Datetime => "datetime" = SAFE_SCALAR(
        [Int64, Int64, Int64, Int64, Int64, Int64] -> Datetime;
        [Date, Time] -> Datetime;
        [Timestamp, opt(String)] -> Datetime;
        [Date] -> Datetime;
        [Datetime] -> Datetime;
        [String] -> Datetime
    ),
    DatetimeAdd => "datetime_add" = SAFE_SCALAR(TEMPORAL_SHIFT_DATETIME_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    DatetimeBucket => "datetime_bucket" = SAFE_SCALAR(
        [Datetime, Interval, opt(Datetime)] -> Datetime;
        [Date, Interval, opt(Date)] -> Date, NoStringCoercion;
        [Timestamp, Interval, opt(Timestamp)] -> Timestamp, NoStringCoercion
    ),
    DatetimeDiff => "datetime_diff" = SAFE_SCALAR(
        [Datetime, Datetime, DatePart] -> Int64;
        [Timestamp, Timestamp, DatePart] -> Int64, NoStringCoercion
    ) {
        coerced_argument_check: Some(|call| check::date_part(call, Difference)),
        null_for_null: Known,
    },
    DatetimeSub => "datetime_sub" = SAFE_SCALAR(TEMPORAL_SHIFT_DATETIME_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    DatetimeTrunc => "datetime_trunc" = SAFE_SCALAR(
        [Datetime, DatePart] -> Datetime;
        [Timestamp, DatePart, opt(String)] -> Timestamp, NoStringCoercion
    ) {
        argument_check: Some(|call| check::date_part(call, Truncate)),
        null_for_null: Known,
    },
    DenseRank => "dense_rank" = ANALYTIC([] -> Int64) { window: Some(ORDERED_WINDOW) },
    DestinationNodeId => "destination_node_id" = GRAPH_SCALAR([GraphEdge] -> String) {
        script_evaluation: Some(Deferred),
    },
    DeterministicDecryptBytes => "deterministic_decrypt_bytes" = SAFE_RUNTIME_SCALAR(DECRYPT_BYTES),
    DeterministicDecryptString => "deterministic_decrypt_string" = SAFE_RUNTIME_SCALAR(DECRYPT_STRING),
    DeterministicEncrypt => "deterministic_encrypt" = SAFE_RUNTIME_SCALAR(ENCRYPT),
    Div => "div" = SAFE_SCALAR(DIV_MOD) { null_for_null: Known },
    DlpDeterministicDecrypt => "dlp_deterministic_decrypt" = REMOTE_SCALAR(DLP_CRYPT),
    DlpDeterministicEncrypt => "dlp_deterministic_encrypt" = REMOTE_SCALAR(DLP_CRYPT),
    DlpKeyChain => "dlp_key_chain" = REMOTE_SCALAR([
        req(String).constrained(&NON_NULL_LITERAL),
        req(Bytes).constrained(&NON_NULL_LITERAL),
    ] -> StructDlpKeyChain),
    Edges => "edges" = GRAPH_SCALAR([GraphPath] -> GraphResult),
    EditDistance => "edit_distance" = RUNTIME_SCALAR(
        [String, String, named_opt(Int64, "max_distance")] -> Int64;
        [Bytes, Bytes, named_opt(Int64, "max_distance")] -> Int64
    ),
    ElementDefinitionName => "element_definition_name" = GRAPH_SCALAR([GraphElement] -> String),
    ElementId => "element_id" = GRAPH_SCALAR([GraphElement] -> String),
    ElementwiseAvg => "elementwise_avg" = AGGREGATE(
        [ArrayInt64] -> ArrayFloat64;
        [ArrayFloat64] -> ArrayFloat64;
        [ArrayNumeric] -> ArrayNumeric;
        [ArrayBigNumeric] -> ArrayBigNumeric;
        [ArrayInterval] -> ArrayInterval
    ),
    ElementwiseSum => "elementwise_sum" = AGGREGATE(
        [ArrayInt64] -> ArrayInt64;
        [ArrayFloat64] -> ArrayFloat64;
        [ArrayNumeric] -> ArrayNumeric;
        [ArrayBigNumeric] -> ArrayBigNumeric;
        [ArrayInterval] -> ArrayInterval
    ),
    EndsWith => "ends_with" = SCALAR(TEXT_PAIR_TO_BOOL) {
        collation: Operates,
        null_for_null: Known,
    },
    Error => "error" = RUNTIME_SCALAR([String] -> Int64),
    EuclideanDistance => "euclidean_distance" = SCALAR(VECTOR_DISTANCE),
    Exp => "exp" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    FarmFingerprint => "farm_fingerprint" = SCALAR([Bytes] -> Int64; [String] -> Int64) {
        null_for_null: Known,
    },
    First => "first" = PLAIN_AGGREGATE([Any1] -> Any1),
    FirstValue => "first_value" = ANALYTIC([req(Any1).constrained(&NON_NULL)] -> Any1) {
        window: Some(VALUE_WINDOW),
    },
    Flatten => "flatten" = SCALAR() { script_evaluation: Some(Unsupported) },
    Float64 => "float64" = SAFE_SCALAR([
        Json,
        named_opt(String, "wide_number_mode").default(&DefaultArgument::String("round")),
    ] -> Float64) { null_for_null: Known },
    Floor => "floor" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    Format => "format" = SAFE_SCALAR([String, rep(Arbitrary)] -> String) {
        coerced_argument_check: Some(super::format::check),
        collation: PropagatesFirst,
    },
    FormatDate => "format_date" = SAFE_SCALAR(
        [String, Date] -> String;
        [String, Datetime] -> String, NoStringCoercion;
        [String, Timestamp, opt(String)] -> String, NoStringCoercion
    ) { null_for_null: Known },
    FormatDatetime => "format_datetime" = SAFE_SCALAR(
        [String, Datetime] -> String;
        [String, Timestamp, opt(String)] -> String, NoStringCoercion
    ) { null_for_null: Known },
    FormatTime => "format_time" = SAFE_SCALAR([String, Time] -> String) { null_for_null: Known },
    FormatTimestamp => "format_timestamp" = SAFE_SCALAR(
        [String, Timestamp, opt(String)] -> String;
        [String, Datetime] -> String, NoStringCoercion
    ) { null_for_null: Known },
    FpeDecrypt => "fpe_decrypt" = SAFE_SCALAR(FPE) {
        script_evaluation: Some(Deferred),
    },
    FpeEncrypt => "fpe_encrypt" = SAFE_SCALAR(FPE) {
        script_evaluation: Some(Deferred),
    },
    FromBase32 => "from_base32" = SAFE_SCALAR([String] -> Bytes) { null_for_null: Known },
    FromBase64 => "from_base64" = SAFE_SCALAR([String] -> Bytes) { null_for_null: Known },
    FromHex => "from_hex" = SAFE_SCALAR([String] -> Bytes) { null_for_null: Known },
    GenerateArray => "generate_array" = RUNTIME_SCALAR(
        [Int64, Int64, opt(Int64)] -> ArrayInt64;
        [Numeric, Numeric, opt(Numeric)] -> ArrayNumeric, Numeric;
        [BigNumeric, BigNumeric, opt(BigNumeric)] -> ArrayBigNumeric, BigNumeric;
        [Float64, Float64, opt(Float64)] -> ArrayFloat64
    ),
    GenerateDateArray => "generate_date_array" = RUNTIME_SCALAR(
        [Date, Date, opt(Int64), opt(DatePart)] -> ArrayDate
    ) {
        argument_check: Some(|call| check::date_part(call, GenerateDates)),
    },
    GenerateRangeArray => "generate_range_array" = RUNTIME_SCALAR(
        [RangeTimestamp, Interval, opt(Bool)] -> ArrayRangeTimestamp;
        [RangeDate, Interval, opt(Bool)] -> ArrayRangeDate;
        [RangeDatetime, Interval, opt(Bool)] -> ArrayRangeDatetime
    ) { argument_check: Some(|call| check::typed_ranges(call, 1)) },
    GenerateTimestampArray => "generate_timestamp_array" = RUNTIME_SCALAR(
        [Timestamp, Timestamp, Int64, DatePart] -> ArrayTimestamp
    ) {
        argument_check: Some(|call| check::date_part(call, GenerateTimestamps)),
    },
    GenerateUuid => "generate_uuid" = RUNTIME_SCALAR([] -> String) {
        column_default: true,
        script_evaluation: Some(Fold),
        volatile: true,
    },
    Greatest => "greatest" = SCALAR([rep(Any1)] -> Any1) {
        constant_expression: RejectedWhenCollated,
        argument_check: Some(check::greatest_least),
        collation: Operates,
        null_for_null: Known,
    },
    Grouping => "grouping" = PLAIN_AGGREGATE([Any1] -> Int64) {
        coerced_argument_check: Some(check::grouping),
    },
    IeeeDivide => "ieee_divide" = SCALAR([Float64, Float64] -> Float64) { null_for_null: Known },
    If => "if" = SCALAR([Bool, Any1, Any1] -> Any1),
    Ifnull => "ifnull" = SCALAR([Any1, Any1] -> Any1),
    Initcap => "initcap" = SAFE_SCALAR([String, opt(String)] -> String) {
        collation: Rejects,
        null_for_null: Known,
    },
    Instr => "instr" = SAFE_SCALAR(
        [String, String, opt(Int64), opt(Int64)] -> Int64;
        [Bytes, Bytes, opt(Int64), opt(Int64)] -> Int64
    ) { collation: Operates, null_for_null: Known },
    Int64 => "int64" = SAFE_SCALAR([Json] -> Int64) { null_for_null: Known },
    IsAcyclic => "is_acyclic" = GRAPH_SCALAR([GraphPath] -> Bool),
    IsFirst => "is_first" = ANALYTIC(LITERAL_OR_PARAMETER_INT64_TO_BOOL) {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
    },
    IsInf => "is_inf" = SCALAR([Float64] -> Bool) { null_for_null: Known },
    IsLast => "is_last" = ANALYTIC(LITERAL_OR_PARAMETER_INT64_TO_BOOL) {
        window: Some(OPTIONALLY_ORDERED_WINDOW),
    },
    IsNan => "is_nan" = SCALAR([Float64] -> Bool) { null_for_null: Known },
    IsSimple => "is_simple" = GRAPH_SCALAR([GraphPath] -> Bool),
    IsTrail => "is_trail" = GRAPH_SCALAR([GraphPath] -> Bool),
    JsonArray => "json_array" = SAFE_SCALAR([rep(Arbitrary)] -> Json) { suggestible: false },
    JsonArrayAppend => "json_array_append" = SAFE_SCALAR([
        Json,
        req(String).constrained(&CONSTANT_EXPRESSION),
        Arbitrary,
        rep(String).constrained(&CONSTANT_EXPRESSION),
        rep(Arbitrary),
        named_literal(Bool, "append_each_element"),
    ] -> Json) { suggestible: false },
    JsonArrayInsert => "json_array_insert" = SAFE_SCALAR([
        Json,
        req(String).constrained(&CONSTANT_EXPRESSION),
        Arbitrary,
        rep(String).constrained(&CONSTANT_EXPRESSION),
        rep(Arbitrary),
        named_literal(Bool, "insert_each_element"),
    ] -> Json) { suggestible: false },
    JsonExtract => "json_extract" = SAFE_SCALAR(JSON_PATH_TO_SAME_TYPE) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonExtractArray => "json_extract_array" = SAFE_SCALAR(JSON_PATH_TO_SAME_TYPE_ARRAY) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonExtractScalar => "json_extract_scalar" = SAFE_SCALAR(JSON_PATH_TO_STRING) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonExtractStringArray => "json_extract_string_array" = SAFE_SCALAR(JSON_PATH_TO_STRING_ARRAY) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonFlatten => "json_flatten" = SAFE_SCALAR([Json] -> ArrayJson) { suggestible: false },
    JsonKeys => "json_keys" = SCALAR([
        Json,
        opt(Int64).default(&DefaultArgument::Int64(i64::MAX)),
        named_opt(String, "mode").default(&DefaultArgument::String("strict")).constrained(&CONSTANT_EXPRESSION),
    ] -> ArrayString),
    JsonObject => "json_object" = SAFE_SCALAR(
        [rep(String), rep(Arbitrary)] -> Json;
        [ArrayString, ArrayAny1] -> Json
    ) { suggestible: false },
    JsonQuery => "json_query" = SAFE_SCALAR(JSON_PATH_TO_SAME_TYPE) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonQueryArray => "json_query_array" = SAFE_SCALAR(JSON_PATH_TO_SAME_TYPE_ARRAY) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonRemove => "json_remove" = SAFE_SCALAR([
        Json,
        req(String).constrained(&CONSTANT_EXPRESSION),
        rep(String).constrained(&CONSTANT_EXPRESSION),
    ] -> Json) { suggestible: false },
    JsonSet => "json_set" = SAFE_SCALAR([
        Json,
        req(String).constrained(&CONSTANT_EXPRESSION),
        Arbitrary,
        rep(String).constrained(&CONSTANT_EXPRESSION),
        rep(Arbitrary),
        named_literal(Bool, "create_if_missing"),
    ] -> Json) { suggestible: false },
    JsonStripNulls => "json_strip_nulls" = SAFE_SCALAR([
        Json,
        opt(String).default(&DefaultArgument::String("$")).constrained(&CONSTANT_EXPRESSION),
        named_opt(Bool, "include_arrays").default(&DefaultArgument::Bool(true)).constrained(&LITERAL_OR_PARAMETER),
        named_opt(Bool, "remove_empty").default(&DefaultArgument::Bool(false)).constrained(&LITERAL_OR_PARAMETER),
    ] -> Json) { suggestible: false },
    JsonType => "json_type" = SCALAR([Json] -> String) { null_for_null: Known },
    JsonValue => "json_value" = SAFE_SCALAR(JSON_PATH_TO_STRING) {
        collation: Rejects,
        null_for_null: Known,
    },
    JsonValueArray => "json_value_array" = SAFE_SCALAR(JSON_PATH_TO_STRING_ARRAY) {
        collation: Rejects,
        null_for_null: Known,
    },
    JustifyDays => "justify_days" = SCALAR([Interval] -> Interval),
    JustifyHours => "justify_hours" = SCALAR([Interval] -> Interval),
    JustifyInterval => "justify_interval" = SCALAR([Interval] -> Interval),
    Labels => "labels" = GRAPH_SCALAR([GraphElement] -> ArrayString),
    Lag => "lag" = ANALYTIC(OFFSET_WITH_DEFAULT) { window: Some(ORDERED_WINDOW) },
    Last => "last" = PLAIN_AGGREGATE([Any1] -> Any1),
    LastDay => "last_day" = SAFE_SCALAR(
        [Date, opt(DatePart)] -> Date;
        [Datetime, opt(DatePart)] -> Date
    ) {
        argument_check: Some(|call| check::date_part(call, LastDay)),
        null_for_null: Known,
    },
    LastValue => "last_value" = ANALYTIC([req(Any1).constrained(&NON_NULL)] -> Any1) {
        window: Some(VALUE_WINDOW),
    },
    LaxBool => "lax_bool" = SCALAR([Json] -> Bool) { suggestible: false, null_for_null: Known },
    LaxFloat64 => "lax_float64" = SCALAR([Json] -> Float64) { null_for_null: Known },
    LaxInt64 => "lax_int64" = SCALAR([Json] -> Int64) { suggestible: false, null_for_null: Known },
    LaxString => "lax_string" = SCALAR([Json] -> String) {
        suggestible: false,
        null_for_null: Known,
    },
    Lead => "lead" = ANALYTIC(OFFSET_WITH_DEFAULT) { window: Some(ORDERED_WINDOW) },
    Least => "least" = SCALAR([rep(Any1)] -> Any1) {
        constant_expression: RejectedWhenCollated,
        argument_check: Some(check::greatest_least),
        collation: Operates,
        null_for_null: Known,
    },
    Left => "left" = SAFE_SCALAR(VALUE_AND_COUNT) { null_for_null: Known },
    Length => "length" = SCALAR(TEXT_TO_INT64) { null_for_null: Known },
    Ln => "ln" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    Log => "log" = SAFE_SCALAR(
        [Float64, opt(Float64)] -> Float64;
        [Numeric, opt(Numeric)] -> Numeric, Numeric;
        [BigNumeric, opt(BigNumeric)] -> BigNumeric, BigNumeric
    ),
    Log10 => "log10" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    LogicalAnd => "logical_and" = AGGREGATE([Bool] -> Bool),
    LogicalOr => "logical_or" = AGGREGATE([Bool] -> Bool),
    Lower => "lower" = SCALAR(TEXT_TO_SAME_TYPE) { null_for_null: Known },
    Lpad => "lpad" = SAFE_RUNTIME_SCALAR(PAD) { null_for_null: Known },
    Ltrim => "ltrim" = SAFE_SCALAR(TRIM_LIKE) { null_for_null: Known },
    MakeInterval => "make_interval" = SCALAR([
        pos_or_named(Int64, "year").default(&DefaultArgument::Int64(0)),
        pos_or_named(Int64, "month").default(&DefaultArgument::Int64(0)),
        pos_or_named(Int64, "day").default(&DefaultArgument::Int64(0)),
        pos_or_named(Int64, "hour").default(&DefaultArgument::Int64(0)),
        pos_or_named(Int64, "minute").default(&DefaultArgument::Int64(0)),
        pos_or_named(Int64, "second").default(&DefaultArgument::Int64(0)),
    ] -> Interval),
    MatchNumber => "match_number" = QUERY_SCALAR([] -> Int64),
    MatchRowNumber => "match_row_number" = QUERY_SCALAR([] -> Int64),
    Max => "max" = AGGREGATE([Any1] -> Any1) {
        argument_check: Some(check::ordering),
        collation: Operates,
    },
    MaxBy => "max_by" = AGGREGATE(BY_EXTREME) {
        constant_expression: Unavailable,
        sql: Some(&BIGQUERY_CALL),
        collation: PropagatesFirst,
        distinct: false,
        having_modifier: false,
        window: None,
    },
    Md5 => "md5" = SCALAR(DIGEST) { null_for_null: Known },
    Min => "min" = AGGREGATE([Any1] -> Any1) {
        argument_check: Some(check::ordering),
        collation: Operates,
    },
    MinBy => "min_by" = AGGREGATE(BY_EXTREME) {
        constant_expression: Unavailable,
        sql: Some(&BIGQUERY_CALL),
        collation: PropagatesFirst,
        distinct: false,
        having_modifier: false,
        window: None,
    },
    Mod => "mod" = SAFE_SCALAR(DIV_MOD) { null_for_null: Known },
    Next => "next" = QUERY_SCALAR(OFFSET),
    Nodes => "nodes" = GRAPH_SCALAR([GraphPath] -> GraphResult),
    Normalize => "normalize" = SCALAR([String, opt(NormalizeMode)] -> String),
    NormalizeAndCasefold => "normalize_and_casefold" = SCALAR(
        [String, opt(NormalizeMode)] -> String
    ) { null_for_null: Known },
    NthValue => "nth_value" = ANALYTIC([Any1, req(Int64).constrained(&POSITIVE_LITERAL)] -> Any1) {
        window: Some(VALUE_WINDOW),
    },
    Ntile => "ntile" = ANALYTIC([req(Int64).constrained(&POSITIVE_LITERAL)] -> Int64) {
        window: Some(ORDERED_WINDOW),
    },
    Nullif => "nullif" = SCALAR([Any1, Any1] -> Any1) {
        constant_expression: RejectedWhenCollated,
        coerced_argument_check: Some(check::equality),
        collation: Operates,
    },
    ParseBignumeric => "parse_bignumeric" = SAFE_SCALAR([String] -> BigNumeric),
    ParseDate => "parse_date" = SAFE_SCALAR([String, String] -> Date),
    ParseDatetime => "parse_datetime" = SAFE_SCALAR([String, String] -> Datetime) {
        null_for_null: Known,
    },
    ParseJson => "parse_json" = SAFE_SCALAR([
        String,
        named_opt(String, "wide_number_mode").default(&DefaultArgument::String("exact")),
    ] -> Json),
    ParseNumeric => "parse_numeric" = SAFE_SCALAR([String] -> Numeric),
    ParseTime => "parse_time" = SAFE_SCALAR([String, String] -> Time) { null_for_null: Known },
    ParseTimestamp => "parse_timestamp" = SAFE_SCALAR([String, String, opt(String)] -> Timestamp) {
        null_for_null: Known,
    },
    Path => "path" = GRAPH_SCALAR([GraphNode, rep(GraphEdge), rep(GraphNode)] -> GraphResult),
    PathFirst => "path_first" = GRAPH_SCALAR([GraphPath] -> GraphResult),
    PathLast => "path_last" = GRAPH_SCALAR([GraphPath] -> GraphResult),
    PathLength => "path_length" = GRAPH_SCALAR([GraphPath] -> Int64),
    PercentRank => "percent_rank" = ANALYTIC([] -> Float64) { window: Some(ORDERED_WINDOW) },
    PercentileCont => "percentile_cont" = AGGREGATE(
        [Float64, req(Float64).constrained(&PERCENTILE)] -> Float64;
        [
            Numeric,
            req(Numeric).constrained(&PERCENTILE),
        ] -> Numeric, AllArgumentsNumericOrBigNumeric;
        [
            BigNumeric,
            req(BigNumeric).constrained(&PERCENTILE),
        ] -> BigNumeric, AllArgumentsNumericOrBigNumeric
    ) { window: Some(WindowSupport { null_handling: true, ..UNORDERED_WINDOW }), distinct: false },
    PercentileDisc => "percentile_disc" = AGGREGATE(
        [req(Any1).constrained(&SUPPORTS_ORDERING), req(Float64).constrained(&PERCENTILE)] -> Any1;
        [
            req(Any1).constrained(&SUPPORTS_ORDERING),
            req(Numeric).constrained(&PERCENTILE),
        ] -> Any1, LastArgumentNumericOrBigNumeric;
        [
            req(Any1).constrained(&SUPPORTS_ORDERING),
            req(BigNumeric).constrained(&PERCENTILE),
        ] -> Any1, LastArgumentNumericOrBigNumeric
    ) {
        window: Some(WindowSupport { null_handling: true, ..UNORDERED_WINDOW }),
        distinct: false,
        collation: Operates,
    },
    Pow => "pow" | "power" = SAFE_SCALAR(DECIMAL_BINARY),
    Prev => "prev" = QUERY_SCALAR(OFFSET),
    PropertyExists => "property_exists" = GRAPH_SCALAR(),
    PropertyNames => "property_names" = GRAPH_SCALAR([GraphElement] -> ArrayString),
    Rand => "rand" = RUNTIME_SCALAR([] -> Float64) {
        column_default: true,
        script_evaluation: Some(Fold),
        volatile: true,
    },
    Range => "range" = SAFE_SCALAR([Any1, Any1] -> RangeAny1) {
        argument_check: Some(check::range_constructor),
    },
    RangeBucket => "range_bucket" = SAFE_SCALAR([Any1, ArrayAny1] -> Int64) {
        constant_expression: RejectedWhenCollated,
        argument_check: Some(check::range_bucket),
        collation: Operates,
    },
    RangeContains => "range_contains" = SCALAR(
        [RangeAny1, RangeAny1] -> Bool;
        [RangeAny1, Any1] -> Bool
    ) { argument_check: Some(|call| check::typed_ranges(call, 1)) },
    RangeEnd => "range_end" = SCALAR([RangeAny1] -> Any1) {
        argument_check: Some(|call| check::typed_ranges(call, 1)),
    },
    RangeIntersect => "range_intersect" = SAFE_SCALAR([RangeAny1, RangeAny1] -> RangeAny1) {
        argument_check: Some(|call| check::typed_ranges(call, 1)),
    },
    RangeOverlaps => "range_overlaps" = SCALAR([RangeAny1, RangeAny1] -> Bool) {
        argument_check: Some(|call| check::typed_ranges(call, 2)),
    },
    RangeStart => "range_start" = SCALAR([RangeAny1] -> Any1) {
        argument_check: Some(|call| check::typed_ranges(call, 1)),
    },
    Rank => "rank" = ANALYTIC([] -> Int64) { window: Some(ORDERED_WINDOW) },
    RegexpContains => "regexp_contains" = SAFE_SCALAR(TEXT_PAIR_TO_BOOL) {
        collation: Rejects,
        null_for_null: Known,
    },
    RegexpExtract => "regexp_extract" | "regexp_substr" = SAFE_SCALAR(
        [String, String, opt(Int64), opt(Int64)] -> String;
        [Bytes, Bytes, opt(Int64), opt(Int64)] -> Bytes
    ) { collation: Rejects, null_for_null: Known },
    RegexpExtractAll => "regexp_extract_all" = SCALAR(
        [String, String] -> ArrayString;
        [Bytes, Bytes] -> ArrayBytes
    ) { collation: Rejects, null_for_null: Known },
    RegexpExtractGroups => "regexp_extract_groups" = SCALAR(
        [String, String] -> RegexpGroups;
        [Bytes, Bytes] -> RegexpGroups
    ) {
        argument_check: Some(check::regexp_groups),
        collation: Rejects,
        suggestible: false,
    },
    RegexpInstr => "regexp_instr" = SAFE_SCALAR(
        [String, String, opt(Int64), opt(Int64), opt(Int64)] -> Int64;
        [Bytes, Bytes, opt(Int64), opt(Int64), opt(Int64)] -> Int64
    ) { collation: Rejects },
    RegexpReplace => "regexp_replace" = SAFE_RUNTIME_SCALAR(TEXT_TRIPLE_TO_SAME_TYPE) {
        collation: Rejects,
        null_for_null: Known,
    },
    Repeat => "repeat" = SAFE_RUNTIME_SCALAR(VALUE_AND_COUNT),
    Replace => "replace" = SAFE_SCALAR(TEXT_TRIPLE_TO_SAME_TYPE) {
        collation: Operates,
        null_for_null: Known,
    },
    Reverse => "reverse" = SCALAR(TEXT_TO_SAME_TYPE) { null_for_null: Known },
    Right => "right" = SAFE_SCALAR(VALUE_AND_COUNT) { null_for_null: Known },
    Round => "round" = SAFE_SCALAR(
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric;
        [Float64, Int64] -> Float64;
        [Numeric, Int64] -> Numeric, Numeric;
        [BigNumeric, Int64] -> BigNumeric, BigNumeric;
        [Numeric, Int64, RoundingMode] -> Numeric, Numeric;
        [BigNumeric, Int64, RoundingMode] -> BigNumeric, BigNumeric
    ) { null_for_null: Known },
    RowNumber => "row_number" = ANALYTIC([] -> Int64) { window: Some(OPTIONALLY_ORDERED_WINDOW) },
    Rpad => "rpad" = SAFE_RUNTIME_SCALAR(PAD) { null_for_null: Known },
    Rtrim => "rtrim" = SAFE_SCALAR(TRIM_LIKE) { null_for_null: Known },
    S2Cellidfrompoint => "s2_cellidfrompoint" = SAFE_RUNTIME_SCALAR(
        [Geography, pos_or_named(Int64, "level").default(&DefaultArgument::Int64(30))] -> Int64
    ) { null_for_null: Known },
    S2Coveringcellids => "s2_coveringcellids" = RUNTIME_SCALAR([
        Geography,
        named_opt(Int64, "min_level").default(&DefaultArgument::Int64(0)),
        named_opt(Int64, "max_level").default(&DefaultArgument::Int64(30)),
        named_opt(Int64, "max_cells").default(&DefaultArgument::Int64(8)),
        named_opt(Float64, "buffer").default(&DefaultArgument::Float64(0.0)),
    ] -> ArrayInt64),
    SafeAdd => "safe_add" = SCALAR(ARITHMETIC_BINARY) { null_for_null: Known },
    SafeConvertBytesToString => "safe_convert_bytes_to_string" = SCALAR([Bytes] -> String) {
        null_for_null: Known,
    },
    SafeDivide => "safe_divide" = SCALAR(DECIMAL_BINARY) { null_for_null: Known },
    SafeMultiply => "safe_multiply" = SCALAR(ARITHMETIC_BINARY) { null_for_null: Known },
    SafeNegate => "safe_negate" = SCALAR(
        [Int64] -> Int64;
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric
    ) { null_for_null: Known },
    SafeSubtract => "safe_subtract" = SCALAR(
        [Int64, Int64] -> Int64;
        [Numeric, Numeric] -> Numeric, Numeric;
        [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric;
        [Float64, Float64] -> Float64, FloatingPoint
    ) { null_for_null: Known },
    Same => "same" = GRAPH_SCALAR([rep(GraphElement)] -> Bool) {
        argument_check: Some(|call| check::minimum_arguments(call, 2)),
    },
    Search => "search" = REMOTE_SCALAR([
        Arbitrary,
        req(String).constrained(&CONSTANT_EXPRESSION),
        named_opt(String, "json_scope").default(&DefaultArgument::String("JSON_VALUES")).constrained(&CONSTANT_EXPRESSION),
        named_opt(String, "analyzer").default(&DefaultArgument::String("LOG_ANALYZER")).constrained(&CONSTANT_EXPRESSION),
        named_opt(String, "analyzer_options").default(&DefaultArgument::String("{}")).constrained(&CONSTANT_EXPRESSION),
    ] -> Bool),
    Sec => "sec" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Sech => "sech" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    SecureContext => "secure_context" = RUNTIME_SCALAR(
        [req(String).constrained(&NON_NULL_LITERAL)] -> String
    ) { safe: RejectedByResolver },
    SessionUser => "session_user" = RUNTIME_SCALAR([] -> String) { column_default: true },
    Sha1 => "sha1" = SCALAR(DIGEST) { null_for_null: Known },
    Sha256 => "sha256" = SCALAR(DIGEST) { null_for_null: Known },
    Sha512 => "sha512" = SCALAR(DIGEST) { null_for_null: Known },
    Sign => "sign" = SCALAR(
        [Int64] -> Int64;
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric
    ) { null_for_null: Known },
    Sin => "sin" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Sinh => "sinh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Soundex => "soundex" = SAFE_SCALAR([String] -> String) { null_for_null: Known },
    SourceNodeId => "source_node_id" = GRAPH_SCALAR([GraphEdge] -> String),
    Split => "split" = SCALAR([String, opt(String)] -> ArrayString; [Bytes, Bytes] -> ArrayBytes) {
        collation: Operates,
        null_for_null: Known,
    },
    Sqrt => "sqrt" = SAFE_SCALAR(DECIMAL_UNARY) { null_for_null: Known },
    StartsWith => "starts_with" = SCALAR(TEXT_PAIR_TO_BOOL) {
        collation: Operates,
        null_for_null: Known,
    },
    StddevPop => "stddev_pop" = AGGREGATE(UNARY_STATISTIC),
    StAngle => "st_angle" = RUNTIME_SCALAR([Geography, Geography, Geography] -> Float64) {
        null_for_null: Known,
    },
    StArea => "st_area" = RUNTIME_SCALAR([Geography, opt(Bool)] -> Float64) {
        null_for_null: Known,
    },
    StAsbinary => "st_asbinary" = RUNTIME_SCALAR([Geography] -> Bytes),
    StAsgeojson => "st_asgeojson" = RUNTIME_SCALAR([Geography, opt(Int64)] -> String) {
        null_for_null: Known,
    },
    StAstext => "st_astext" = RUNTIME_SCALAR([Geography] -> String) { null_for_null: Known },
    StAzimuth => "st_azimuth" = RUNTIME_SCALAR([Geography, Geography] -> Float64) {
        null_for_null: Known,
    },
    StBoundary => "st_boundary" = RUNTIME_SCALAR([Geography] -> Geography) { null_for_null: Known },
    StBoundingbox => "st_boundingbox" = RUNTIME_SCALAR([Geography] -> GeographyBoundingBox),
    StBuffer => "st_buffer" = SAFE_RUNTIME_SCALAR([
        Geography,
        Float64,
        pos_or_named(Float64, "num_seg_quarter_circle").default(&DefaultArgument::Float64(8.0)),
        pos_or_named(Bool, "use_spheroid").default(&DefaultArgument::Bool(false)),
        named_opt(String, "endcap").default(&DefaultArgument::String("ROUND")),
        named_opt(String, "side").default(&DefaultArgument::String("BOTH")),
    ] -> Geography) { null_for_null: Known },
    StBufferwithtolerance => "st_bufferwithtolerance" = SAFE_RUNTIME_SCALAR([
        Geography,
        Float64,
        pos_or_named(Float64, "tolerance_meters").required(),
        pos_or_named(Bool, "use_spheroid").default(&DefaultArgument::Bool(false)),
        named_opt(String, "endcap").default(&DefaultArgument::String("ROUND")),
        named_opt(String, "side").default(&DefaultArgument::String("BOTH")),
    ] -> Geography) { null_for_null: Known },
    StCentroid => "st_centroid" = RUNTIME_SCALAR([Geography] -> Geography) { null_for_null: Known },
    StCentroidAgg => "st_centroid_agg" = AGGREGATE([Geography] -> Geography),
    StClosestpoint => "st_closestpoint" = RUNTIME_SCALAR(
        [Geography, Geography, opt(Bool)] -> Geography
    ) { null_for_null: Known },
    StClusterdbscan => "st_clusterdbscan" = ANALYTIC([
        Geography,
        req(Float64).constrained(&NON_NEGATIVE_LITERAL),
        req(Int64).constrained(&NON_NEGATIVE_LITERAL),
    ] -> Int64) { window: Some(OPTIONALLY_ORDERED_WINDOW) },
    StContains => "st_contains" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StConvexhull => "st_convexhull" = RUNTIME_SCALAR([Geography] -> Geography) {
        null_for_null: Known,
    },
    StCoveredby => "st_coveredby" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StCovers => "st_covers" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StDifference => "st_difference" = RUNTIME_SCALAR([Geography, Geography] -> Geography) {
        null_for_null: Known,
    },
    StDimension => "st_dimension" = RUNTIME_SCALAR([Geography] -> Int64) { null_for_null: Known },
    StDisjoint => "st_disjoint" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool),
    StDistance => "st_distance" = RUNTIME_SCALAR(GEOGRAPHY_PAIR_MEASURE) { null_for_null: Known },
    StDump => "st_dump" = RUNTIME_SCALAR([Geography, opt(Int64)] -> ArrayGeography) {
        null_for_null: Known,
    },
    StDwithin => "st_dwithin" = SAFE_RUNTIME_SCALAR(
        [Geography, Geography, Float64, opt(Bool)] -> Bool
    ) { null_for_null: Known },
    StEndpoint => "st_endpoint" = SAFE_RUNTIME_SCALAR([Geography] -> Geography) {
        null_for_null: Known,
    },
    StEquals => "st_equals" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StExtent => "st_extent" = AGGREGATE([Geography] -> GeographyBoundingBox),
    StExteriorring => "st_exteriorring" = SAFE_RUNTIME_SCALAR([Geography] -> Geography) {
        null_for_null: Known,
    },
    StGeogfrom => "st_geogfrom" = SAFE_RUNTIME_SCALAR([Bytes] -> Geography; [String] -> Geography),
    StGeogfromgeojson => "st_geogfromgeojson" = SAFE_RUNTIME_SCALAR(
        [String] -> Geography;
        [String, flag("make_valid")] -> Geography
    ) { null_for_null: Known },
    StGeogfromtext => "st_geogfromtext" = SAFE_RUNTIME_SCALAR(
        [String, opt(Bool).constrained(&LITERAL_OR_PARAMETER)] -> Geography;
        [String, flag("oriented"), flag("planar"), flag("make_valid")] -> Geography
    ) { null_for_null: Known },
    StGeogfromwkb => "st_geogfromwkb" = SAFE_RUNTIME_SCALAR(
        [Bytes] -> Geography;
        [String] -> Geography;
        [Bytes, flag("oriented"), flag("planar"), flag("make_valid")] -> Geography;
        [String, flag("oriented"), flag("planar"), flag("make_valid")] -> Geography
    ) { null_for_null: Known },
    StGeogpoint => "st_geogpoint" = SAFE_RUNTIME_SCALAR([Float64, Float64] -> Geography) {
        column_default: true,
        null_for_null: Known,
    },
    StGeogpointfromgeohash => "st_geogpointfromgeohash" = SAFE_RUNTIME_SCALAR(
        [String] -> Geography
    ),
    StGeohash => "st_geohash" = RUNTIME_SCALAR([Geography, opt(Int64)] -> String),
    StGeometrytype => "st_geometrytype" = RUNTIME_SCALAR([Geography] -> String) {
        null_for_null: Known,
    },
    StHausdorffdistance => "st_hausdorffdistance" = RUNTIME_SCALAR([
        Geography,
        Geography,
        named_opt(Bool, "directed").default(&DefaultArgument::Bool(false)),
    ] -> Float64) { null_for_null: Known },
    StHausdorffdwithin => "st_hausdorffdwithin" = RUNTIME_SCALAR([
        Geography,
        Geography,
        Float64,
        named_opt(Bool, "directed").default(&DefaultArgument::Bool(false)),
    ] -> Bool) { null_for_null: Known },
    StInteriorrings => "st_interiorrings" = SAFE_RUNTIME_SCALAR([Geography] -> ArrayGeography) {
        null_for_null: Known,
    },
    StIntersection => "st_intersection" = RUNTIME_SCALAR([Geography, Geography] -> Geography) {
        null_for_null: Known,
    },
    StIntersects => "st_intersects" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StIntersectsbox => "st_intersectsbox" = RUNTIME_SCALAR(
        [Geography, Float64, Float64, Float64, Float64] -> Bool
    ) { null_for_null: Known },
    StIsclosed => "st_isclosed" = RUNTIME_SCALAR([Geography] -> Bool) { null_for_null: Known },
    StIscollection => "st_iscollection" = RUNTIME_SCALAR([Geography] -> Bool) {
        null_for_null: Known,
    },
    StIsempty => "st_isempty" = RUNTIME_SCALAR([Geography] -> Bool) { null_for_null: Known },
    StIsring => "st_isring" = RUNTIME_SCALAR([Geography] -> Bool) { null_for_null: Known },
    StLength => "st_length" = RUNTIME_SCALAR([Geography, opt(Bool)] -> Float64) {
        null_for_null: Known,
    },
    StLineinterpolatepoint => "st_lineinterpolatepoint" = RUNTIME_SCALAR(
        [Geography, Float64] -> Geography
    ),
    StLinelocatepoint => "st_linelocatepoint" = RUNTIME_SCALAR([Geography, Geography] -> Float64) {
        null_for_null: Known,
    },
    StLinesubstring => "st_linesubstring" = RUNTIME_SCALAR(
        [Geography, Float64, Float64] -> Geography
    ) { null_for_null: Known },
    StMakeline => "st_makeline" = SAFE_RUNTIME_SCALAR(GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY) {
        null_for_null: Known,
    },
    StMakepolygon => "st_makepolygon" = SAFE_RUNTIME_SCALAR(
        [Geography, opt(ArrayGeography)] -> Geography
    ) { null_for_null: Known },
    StMakepolygonoriented => "st_makepolygonoriented" = SAFE_RUNTIME_SCALAR(
        [ArrayGeography] -> Geography
    ) { null_for_null: Known },
    StMaxdistance => "st_maxdistance" = RUNTIME_SCALAR(GEOGRAPHY_PAIR_MEASURE) {
        null_for_null: Known,
    },
    StNearestNeighbors => "st_nearest_neighbors" = AGGREGATE(
        [Any1, Geography, Geography, Int64] -> NearestNeighbors
    ),
    StNpoints => "st_npoints" = RUNTIME_SCALAR([Geography] -> Int64),
    StNumgeometries => "st_numgeometries" = RUNTIME_SCALAR([Geography] -> Int64) {
        null_for_null: Known,
    },
    StNumpoints => "st_numpoints" = RUNTIME_SCALAR([Geography] -> Int64) { null_for_null: Known },
    StPerimeter => "st_perimeter" = RUNTIME_SCALAR([Geography, opt(Bool)] -> Float64) {
        null_for_null: Known,
    },
    StPointn => "st_pointn" = SAFE_RUNTIME_SCALAR([Geography, Int64] -> Geography) {
        null_for_null: Known,
    },
    StRegionstats => "st_regionstats" = REMOTE_SCALAR([
        Geography,
        String,
        pos_or_named(String, "band"),
        named_opt(String, "include"),
        named_literal(Json, "options"),
    ] -> GeographyRegionStats),
    StSimplify => "st_simplify" = RUNTIME_SCALAR([Geography, Float64] -> Geography) {
        null_for_null: Known,
    },
    StSnaptogrid => "st_snaptogrid" = RUNTIME_SCALAR([Geography, Float64] -> Geography) {
        null_for_null: Known,
    },
    StStartpoint => "st_startpoint" = SAFE_RUNTIME_SCALAR([Geography] -> Geography) {
        null_for_null: Known,
    },
    StTouches => "st_touches" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StUnion => "st_union" = RUNTIME_SCALAR(GEOGRAPHY_PAIR_OR_ARRAY_TO_GEOGRAPHY) {
        null_for_null: Known,
    },
    StUnionAgg => "st_union_agg" = AGGREGATE([Geography] -> Geography),
    StWithin => "st_within" = SAFE_RUNTIME_SCALAR([Geography, Geography] -> Bool) {
        null_for_null: Known,
    },
    StX => "st_x" = SAFE_RUNTIME_SCALAR([Geography] -> Float64),
    StY => "st_y" = SAFE_RUNTIME_SCALAR([Geography] -> Float64),
    StddevSamp => "stddev_samp" | "stddev" = AGGREGATE(UNARY_STATISTIC),
    String => "string" = SAFE_SCALAR(
        [Timestamp, opt(String)] -> String;
        [Date] -> String;
        [Time] -> String;
        [Datetime] -> String;
        [Json] -> String
    ) { null_for_null: KnownOverJson },
    StringAgg => "string_agg" = AGGREGATE(
        [String] -> String;
        [String, req(String).constrained(&NON_NULL_LITERAL)] -> String;
        [Bytes] -> Bytes;
        [Bytes, req(Bytes).constrained(&NON_NULL_LITERAL)] -> Bytes
    ) { order_by_arguments: true },
    Strpos => "strpos" = SCALAR([String, String] -> Int64; [Bytes, Bytes] -> Int64) {
        collation: Operates,
        null_for_null: Known,
    },
    Substr => "substr" | "substring" = SAFE_SCALAR(
        [String, Int64, opt(Int64)] -> String;
        [Bytes, Int64, opt(Int64)] -> Bytes
    ) { null_for_null: KnownByOwnName },
    Sum => "sum" = AGGREGATE(
        [Int64] -> Int64;
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric;
        [Interval] -> Interval
    ),
    Tan => "tan" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    Tanh => "tanh" = SAFE_SCALAR([Float64] -> Float64) { null_for_null: Known },
    TextAnalyze => "text_analyze" = REMOTE_SCALAR([
        String,
        named_opt(String, "analyzer").default(&DefaultArgument::String("LOG_ANALYZER")),
        named_opt(String, "analyzer_options").default(&DefaultArgument::String("{}")),
    ] -> ArrayString),
    TfIdf => "tf_idf" = ML_ANALYTIC(ML_TERM_COUNTS -> ArrayIndexValue) { coerced_argument_check: Some(ml::exact_input) },
    Time => "time" = SAFE_SCALAR(
        [Int64, Int64, Int64] -> Time;
        [Timestamp, opt(String)] -> Time;
        [Datetime] -> Time;
        [Time] -> Time
    ),
    TimeAdd => "time_add" = SAFE_SCALAR([Time, Int64, DatePart] -> Time) {
        argument_check: Some(|call| check::date_part(call, ShiftTime)),
        null_for_null: Known,
    },
    TimeDiff => "time_diff" = SAFE_SCALAR([Time, Time, DatePart] -> Int64) {
        argument_check: Some(|call| check::date_part(call, Difference)),
        null_for_null: Known,
    },
    TimeSub => "time_sub" = SAFE_SCALAR([Time, Int64, DatePart] -> Time) {
        argument_check: Some(|call| check::date_part(call, ShiftTime)),
        null_for_null: Known,
    },
    TimeTrunc => "time_trunc" = SAFE_SCALAR([Time, DatePart] -> Time) {
        argument_check: Some(|call| check::date_part(call, Truncate)),
        null_for_null: Known,
    },
    Timestamp => "timestamp" = SAFE_SCALAR(
        [String, opt(String)] -> Timestamp;
        [Date, opt(String)] -> Timestamp;
        [Datetime, opt(String)] -> Timestamp;
        [Timestamp] -> Timestamp
    ) { null_for_null: Known },
    TimestampAdd => "timestamp_add" = SAFE_SCALAR(TEMPORAL_SHIFT_TIMESTAMP_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    TimestampBucket => "timestamp_bucket" = SAFE_SCALAR(
        [Timestamp, Interval, opt(Timestamp)] -> Timestamp;
        [Datetime, Interval, opt(Datetime)] -> Datetime, NoStringCoercion;
        [Date, Interval, opt(Date)] -> Date, NoStringCoercion
    ),
    TimestampDiff => "timestamp_diff" = SAFE_SCALAR(
        [Timestamp, Timestamp, DatePart] -> Int64;
        [Datetime, Datetime, DatePart] -> Int64, NoStringCoercion
    ) {
        coerced_argument_check: Some(|call| check::date_part(call, Difference)),
        null_for_null: Known,
    },
    TimestampFromUnixMicros => "timestamp_from_unix_micros" = SAFE_SCALAR(INT64_OR_TIMESTAMP_TO_TIMESTAMP) {
        suggestible: false,
    },
    TimestampFromUnixMillis => "timestamp_from_unix_millis" = SAFE_SCALAR(INT64_OR_TIMESTAMP_TO_TIMESTAMP) {
        suggestible: false,
    },
    TimestampFromUnixSeconds => "timestamp_from_unix_seconds" = SAFE_SCALAR(INT64_OR_TIMESTAMP_TO_TIMESTAMP) {
        suggestible: false,
    },
    TimestampMicros => "timestamp_micros" = SAFE_SCALAR([Int64] -> Timestamp) {
        null_for_null: Known,
    },
    TimestampMillis => "timestamp_millis" = SAFE_SCALAR([Int64] -> Timestamp) {
        null_for_null: Known,
    },
    TimestampSeconds => "timestamp_seconds" = SAFE_SCALAR([Int64] -> Timestamp) {
        null_for_null: Known,
    },
    TimestampSub => "timestamp_sub" = SAFE_SCALAR(TEMPORAL_SHIFT_TIMESTAMP_FIRST) {
        argument_check: Some(|call| check::date_part(call, Shift)),
        null_for_null: Known,
    },
    TimestampTrunc => "timestamp_trunc" = SAFE_SCALAR(
        [Timestamp, DatePart, opt(String)] -> Timestamp;
        [Datetime, DatePart] -> Datetime, NoStringCoercion
    ) {
        argument_check: Some(|call| check::date_part(call, Truncate)),
        null_for_null: Known,
    },
    ToBase32 => "to_base32" = SCALAR([Bytes] -> String) { null_for_null: Known },
    ToBase64 => "to_base64" = SCALAR([Bytes] -> String) { null_for_null: Known },
    ToCodePoints => "to_code_points" = SAFE_SCALAR([String] -> ArrayInt64; [Bytes] -> ArrayInt64) {
        null_for_null: Known,
    },
    ToHex => "to_hex" = SCALAR([Bytes] -> String) { null_for_null: Known },
    ToJson => "to_json" = SCALAR([
        Any1,
        named_opt(Bool, "stringify_wide_numbers").default(&DefaultArgument::Bool(false)),
    ] -> Json),
    ToJsonString => "to_json_string" = SCALAR([Any1, opt(Bool)] -> String) {
        collation: Ignores,
    },
    Translate => "translate" = SAFE_SCALAR(TEXT_TRIPLE_TO_SAME_TYPE) { collation: Rejects },
    Trim => "trim" = SAFE_SCALAR(TRIM_LIKE) { null_for_null: Known },
    Trunc => "trunc" = SAFE_SCALAR(
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric;
        [Float64, Int64] -> Float64;
        [Numeric, Int64] -> Numeric, Numeric;
        [BigNumeric, Int64] -> BigNumeric, BigNumeric
    ) { null_for_null: Known },
    Typeof => "typeof" = SAFE_SCALAR([Arbitrary] -> String) { collation: Ignores },
    Unicode => "unicode" = SAFE_SCALAR([String] -> Int64) { null_for_null: Known },
    UnixDate => "unix_date" = SCALAR([Date] -> Int64) { null_for_null: Known },
    UnixMicros => "unix_micros" = SCALAR([Timestamp] -> Int64) { null_for_null: Known },
    UnixMillis => "unix_millis" = SCALAR([Timestamp] -> Int64) { null_for_null: Known },
    UnixSeconds => "unix_seconds" = SCALAR([Timestamp] -> Int64) { null_for_null: Known },
    Upper => "upper" = SCALAR(TEXT_TO_SAME_TYPE) { null_for_null: Known },
    VarPop => "var_pop" = AGGREGATE(UNARY_STATISTIC),
    VarSamp => "var_samp" | "variance" = AGGREGATE(UNARY_STATISTIC),
    ZstdCompress => "zstd_compress" = SCALAR(
        [Bytes, pos_or_named(Int64, "level").default(&DefaultArgument::Int64(3))] -> Bytes;
        [String, pos_or_named(Int64, "level").default(&DefaultArgument::Int64(3))] -> Bytes
    ) { script_evaluation: Some(Deferred), suggestible: false },
    ZstdDecompressToBytes => "zstd_decompress_to_bytes" = RUNTIME_SCALAR(
        [Bytes, named_opt(Int64, "size_limit").default(&DefaultArgument::Int64(1 << 30))] -> Bytes
    ) { suggestible: false },
    ZstdDecompressToString => "zstd_decompress_to_string" = RUNTIME_SCALAR(
        [Bytes, named_opt(Int64, "size_limit").default(&DefaultArgument::Int64(1 << 30))] -> String
    ) { suggestible: false },
    AeadDecryptBytes => "aead.decrypt_bytes" = SAFE_RUNTIME_SCALAR(DECRYPT_BYTES),
    AeadDecryptString => "aead.decrypt_string" = SAFE_RUNTIME_SCALAR(DECRYPT_STRING),
    AeadEncrypt => "aead.encrypt" = SAFE_RUNTIME_SCALAR(ENCRYPT) { volatile: true },
    AeadEnvelopeDecryptBytes => "aead.envelope_decrypt_bytes" = SAFE_RUNTIME_SCALAR(
        [String, Bytes, Bytes, Bytes] -> Bytes
    ),
    AeadEnvelopeDecryptString => "aead.envelope_decrypt_string" = SAFE_RUNTIME_SCALAR(
        [String, Bytes, Bytes, String] -> String
    ),
    AeadEnvelopeEncrypt => "aead.envelope_encrypt" = SAFE_RUNTIME_SCALAR(
        [String, Bytes, String, String] -> Bytes;
        [String, Bytes, Bytes, Bytes] -> Bytes
    ) { volatile: true },
    AiAgg => "ai.agg" = AGGREGATE(
        [
            Any1,
            pos_named(Any2, "instruction").constrained(&LITERAL_OR_PARAMETER),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Float64, "max_error_ratio"),
        ] -> String;
        [
            Any1,
            pos_named(Any2, "instruction").constrained(&LITERAL_OR_PARAMETER),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Float64, "max_error_ratio"),
            named_literal(String, "output_schema"),
        ] -> AiAggregate
    ) { constant_expression: Unavailable, sql: Some(&BIGQUERY_CALL), window: None, coerced_argument_check: Some(ai::agg) },
    AiClassify => "ai.classify" = REMOTE_SCALAR(
        [
            pos_or_named(Any1, "input").required(),
            pos_or_named(Any2, "categories").required().constrained(&LITERAL_OR_PARAMETER),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Json, "model_params"),
            named_opt(ArrayAny4, "embeddings"),
            named_opt(ArrayAny3, "examples"),
            named_literal(Float64, "max_error_ratio"),
            named_literal(String, "optimization_mode"),
        ] -> String;
        [
            pos_or_named(Any1, "input").required(),
            pos_or_named(Any2, "categories").required().constrained(&LITERAL_OR_PARAMETER),
            named_opt(String, "output_mode").required(),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Json, "model_params"),
            named_opt(ArrayAny4, "embeddings"),
            named_opt(ArrayAny3, "examples"),
            named_literal(Float64, "max_error_ratio"),
            named_literal(String, "optimization_mode"),
        ] -> AiCategories
    ) { collation: Ignores, coerced_argument_check: Some(ai::classify) },
    AiCountTokens => "ai.count_tokens" = REMOTE_SCALAR([
        String,
        named_opt(String, "endpoint"),
        named_opt(String, "title"),
        named_opt(String, "model"),
    ] -> AiTokenCount),
    AiEmbed => "ai.embed" = REMOTE_SCALAR(
        [
            pos_or_named(String, "content").required(),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(String, "task_type"),
            named_opt(String, "title"),
            named_literal(Json, "model_params"),
        ] -> AiEmbedding;
        [
            pos_or_named(Any1, "content").required(),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Json, "model_params"),
        ] -> AiEmbedding;
        [
            pos_or_named(String, "content").required(),
            named_literal(String, "model").required(),
            named_literal(String, "task_type"),
        ] -> AiEmbedding
    ) { coerced_argument_check: Some(ai::embed) },
    AiGenerate => "ai.generate" = REMOTE_SCALAR(
        [
            pos_or_named(Arbitrary, "prompt").required(),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Json, "model_params"),
            named_literal(String, "output_schema"),
            named_literal(String, "request_type"),
        ] -> AiGenerated;
        [
            pos_or_named(String, "prompt").required(),
            named_literal(String, "model").required(),
        ] -> AiGenerated
    ) { coerced_argument_check: Some(ai::generate) },
    AiGenerateBool => "ai.generate_bool" = REMOTE_SCALAR(AI_GENERATE_SCALAR -> AiGenerateBool) { coerced_argument_check: Some(ai::generate) },
    AiGenerateDouble => "ai.generate_double" = REMOTE_SCALAR(AI_GENERATE_SCALAR -> AiGenerateFloat64) { coerced_argument_check: Some(ai::generate) },
    AiGenerateInt => "ai.generate_int" = REMOTE_SCALAR(AI_GENERATE_SCALAR -> AiGenerateInt64) { coerced_argument_check: Some(ai::generate) },
    AiIf => "ai.if" = RUNTIME_SCALAR([
        pos_or_named(Any1, "prompt").required(),
        named_literal(String, "connection_id"),
        named_literal(String, "endpoint"),
        named_literal(Json, "model_params"),
        named_opt(ArrayAny2, "embeddings"),
        named_opt(ArrayAny3, "examples"),
        named_literal(Float64, "max_error_ratio"),
        named_literal(String, "optimization_mode"),
    ] -> Bool) { sql: Some(&BIGQUERY_CALL), coerced_argument_check: Some(ai::condition) },
    AiScore => "ai.score" = REMOTE_SCALAR([
        pos_or_named(Any1, "prompt").required(),
        named_literal(String, "connection_id"),
        named_literal(String, "endpoint"),
        named_literal(Json, "model_params"),
        named_literal(Float64, "max_error_ratio"),
    ] -> Float64) { coerced_argument_check: Some(ai::score) },
    AiSimilarity => "ai.similarity" = REMOTE_SCALAR(
        [
            pos_or_named(Any1, "content1").required(),
            pos_or_named(Any2, "content2").required(),
            named_literal(String, "connection_id"),
            named_literal(String, "endpoint"),
            named_literal(Json, "model_params"),
        ] -> Float64;
        [
            pos_or_named(String, "content1").required(),
            pos_or_named(String, "content2").required(),
            named_literal(String, "model").required(),
        ] -> Float64
    ) { coerced_argument_check: Some(ai::similarity) },
    AiParseDocument => "ai.parse_document" = REMOTE_SCALAR([
        pos_or_named(Any1, "document").required(),
        named_literal(String, "connection_id"),
        named_opt(Json, "options").constrained(&ANALYSIS_TIME_CONSTANT),
    ] -> Json) { coerced_argument_check: Some(ai::parse_document) },
    AiTranslate => "ai.translate" = REMOTE_SCALAR([
        pos_or_named(String, "content").required(),
        pos_or_named(String, "target_language").required(),
        named_opt(String, "source_language"),
        named_opt(String, "model").constrained(&ANALYSIS_TIME_CONSTANT),
        named_opt(Bool, "return_details").constrained(&ANALYSIS_TIME_CONSTANT),
        named_opt(Json, "options").constrained(&ANALYSIS_TIME_CONSTANT),
    ] -> AiTranslation) { coerced_argument_check: Some(ai::translate) },
    HllCountExtract => "hll_count.extract" = SAFE_SCALAR([Bytes] -> Int64),
    HllCountInit => "hll_count.init" = AGGREGATE(
        [Int64, opt(Int64).constrained(&HLL_PRECISION)] -> Bytes;
        [Numeric, opt(Int64).constrained(&HLL_PRECISION)] -> Bytes, Numeric;
        [BigNumeric, opt(Int64).constrained(&HLL_PRECISION)] -> Bytes, BigNumeric;
        [String, opt(Int64).constrained(&HLL_PRECISION)] -> Bytes;
        [Bytes, opt(Int64).constrained(&HLL_PRECISION)] -> Bytes
    ) { collation: Operates },
    HllCountMerge => "hll_count.merge" = AGGREGATE([Bytes] -> Int64),
    HllCountMergePartial => "hll_count.merge_partial" = AGGREGATE([Bytes] -> Bytes),
    KeysAddKeyFromRawBytes => "keys.add_key_from_raw_bytes" = SAFE_RUNTIME_SCALAR(
        [Bytes, String, Bytes] -> Bytes
    ) { argument_check: Some(|call| check::key_type(call, 1, &["AES_CBC_PKCS", "AES_GCM"])) },
    KeysKeysetChain => "keys.keyset_chain" = SAFE_RUNTIME_SCALAR(
        [
            req(String).constrained(&NON_NULL_LITERAL),
            req(Bytes).constrained(&NON_NULL_CONSTANT_EXPRESSION),
            Bytes,
        ] -> StructKeysetChain;
        [
            req(String).constrained(&NON_NULL_LITERAL),
            req(Bytes).constrained(&NON_NULL_CONSTANT_EXPRESSION),
        ] -> StructKeysetChain
    ),
    KeysKeysetFromJson => "keys.keyset_from_json" = SAFE_RUNTIME_SCALAR([String] -> Bytes),
    KeysKeysetLength => "keys.keyset_length" = SAFE_RUNTIME_SCALAR([Bytes] -> Int64),
    KeysKeysetToJson => "keys.keyset_to_json" = SAFE_RUNTIME_SCALAR([Bytes] -> String),
    KeysNewKeyset => "keys.new_keyset" = SAFE_RUNTIME_SCALAR(
        [String] -> Bytes;
        [String, named_opt(String, "metadata").required()] -> Bytes
    ) {
        argument_check: Some(|call| check::key_type(call, 0, NEW_KEY_TYPES)),
        volatile: true,
    },
    KeysNewWrappedKeyset => "keys.new_wrapped_keyset" = RUNTIME_SCALAR(
        [String, String] -> Bytes;
        [String, String, named_opt(String, "metadata").required()] -> Bytes
    ) {
        argument_check: Some(|call| check::key_type(call, 1, NEW_KEY_TYPES)),
        volatile: true,
    },
    KeysRewrapKeyset => "keys.rewrap_keyset" = RUNTIME_SCALAR([String, String, Bytes] -> Bytes) {
        volatile: true,
    },
    KeysRotateKeyset => "keys.rotate_keyset" = SAFE_RUNTIME_SCALAR([Bytes, String] -> Bytes) {
        argument_check: Some(|call| check::key_type(call, 1, ROTATED_KEY_TYPES)),
        volatile: true,
    },
    KeysRotateWrappedKeyset => "keys.rotate_wrapped_keyset" = RUNTIME_SCALAR(
        [String, Bytes, String] -> Bytes
    ) { argument_check: Some(|call| check::key_type(call, 2, ROTATED_KEY_TYPES)), volatile: true },
    KllQuantilesExtractFloat64 => "kll_quantiles.extract_float64" = SCALAR(
        [Bytes, req(Int64).constrained(&KLL_QUANTILE_COUNT)] -> ArrayFloat64
    ) { script_evaluation: Some(Deferred), suggestible: false },
    KllQuantilesExtractInt64 => "kll_quantiles.extract_int64" = SCALAR(
        [Bytes, req(Int64).constrained(&KLL_QUANTILE_COUNT)] -> ArrayInt64
    ),
    KllQuantilesExtractPointFloat64 => "kll_quantiles.extract_point_float64" = SCALAR(
        [Bytes, req(Float64).constrained(&KLL_PHI)] -> Float64
    ) { script_evaluation: Some(Deferred), suggestible: false },
    KllQuantilesExtractPointInt64 => "kll_quantiles.extract_point_int64" = SCALAR(
        [Bytes, req(Float64).constrained(&KLL_PHI)] -> Int64
    ),
    KllQuantilesInitFloat64 => "kll_quantiles.init_float64" = AGGREGATE([
        Float64,
        opt(Int64).default(&DefaultArgument::Int64(1000)).constrained(&NON_NULL_LITERAL),
        named_opt(Int64, "weight").default(&DefaultArgument::Int64(1)),
    ] -> Bytes) { suggestible: false },
    KllQuantilesInitInt64 => "kll_quantiles.init_int64" = AGGREGATE([
        Int64,
        opt(Int64).default(&DefaultArgument::Int64(1000)).constrained(&NON_NULL_LITERAL),
        named_opt(Int64, "weight").default(&DefaultArgument::Int64(1)),
    ] -> Bytes),
    KllQuantilesMergeFloat64 => "kll_quantiles.merge_float64" = AGGREGATE(
        [Bytes, req(Int64).constrained(&POSITIVE_LITERAL)] -> ArrayFloat64
    ) { suggestible: false },
    KllQuantilesMergeInt64 => "kll_quantiles.merge_int64" = AGGREGATE(
        [Bytes, req(Int64).constrained(&POSITIVE_LITERAL)] -> ArrayInt64
    ),
    KllQuantilesMergePartial => "kll_quantiles.merge_partial" = AGGREGATE([Bytes] -> Bytes),
    KllQuantilesMergePointFloat64 => "kll_quantiles.merge_point_float64" = AGGREGATE(
        [Bytes, req(Float64).constrained(&PERCENTILE)] -> Float64
    ) { suggestible: false },
    KllQuantilesMergePointInt64 => "kll_quantiles.merge_point_int64" = AGGREGATE(
        [Bytes, req(Float64).constrained(&PERCENTILE)] -> Int64
    ),
    MlBagOfWords => "ml.bag_of_words" = ML_ANALYTIC(ML_TERM_COUNTS -> MlSparse) { coerced_argument_check: Some(ml::encoder) },
    MlBucketize => "ml.bucketize" = REMOTE_SCALAR([
        Float64,
        req(ArrayAny1).constrained(&NON_NULL),
        opt(Bool).constrained(&NON_NULL_LITERAL),
        opt(String).constrained(&NON_NULL_LITERAL),
    ] -> String) { coerced_argument_check: Some(ml::bucketize) },
    MlConvertColorSpace => "ml.convert_color_space" = REMOTE_SCALAR(
        [MlImageFloat64, String] -> MlImageFloat64;
        [MlImageInt64, String] -> MlImageFloat64
    ),
    MlConvertImageType => "ml.convert_image_type" = REMOTE_SCALAR([MlImageFloat64] -> MlImageInt64),
    MlDecodeImage => "ml.decode_image" = REMOTE_SCALAR([Bytes] -> MlImageFloat64) {
        suggestible: false,
    },
    MlDistance => "ml.distance" = REMOTE_SCALAR(
        [ArrayAny1, ArrayAny2, opt(String).constrained(&NON_NULL_LITERAL)] -> Float64
    ) { coerced_argument_check: Some(ml::distance) },
    MlFeatureCross => "ml.feature_cross" = REMOTE_SCALAR(ML_STRUCT_EXPANSION),
    MlHashBucketize => "ml.hash_bucketize" = REMOTE_SCALAR(
        [String, req(Int64).constrained(&NON_NULL_LITERAL)] -> Int64
    ),
    MlImputer => "ml.imputer" = ML_ANALYTIC(
        [String, req(String).constrained(&NON_NULL_LITERAL)] -> String;
        [Float64, req(String).constrained(&NON_NULL_LITERAL)] -> Float64
    ) { coerced_argument_check: Some(ml::imputer) },
    MlLabelEncoder => "ml.label_encoder" = ML_ANALYTIC([
        String,
        opt(Int64).constrained(&VOCABULARY_SIZE),
        opt(Int64).constrained(&NON_NEGATIVE_LITERAL),
    ] -> Int64) { coerced_argument_check: Some(ml::encoder) },
    MlLpNorm => "ml.lp_norm" = REMOTE_SCALAR(
        [ArrayAny1, opt(Float64).constrained(&NON_NULL_LITERAL)] -> Float64
    ) { coerced_argument_check: Some(ml::lp_norm) },
    MlMaxAbsScaler => "ml.max_abs_scaler" = ML_ANALYTIC([Float64] -> Float64) { coerced_argument_check: Some(|call| ml::not_constant(call, "input")) },
    MlMinMaxScaler => "ml.min_max_scaler" = ML_ANALYTIC([Float64] -> Float64) { coerced_argument_check: Some(|call| ml::not_constant(call, "input")) },
    MlMultiHotEncoder => "ml.multi_hot_encoder" = ML_ANALYTIC(ML_ARRAY_ENCODER) { coerced_argument_check: Some(ml::encoder) },
    MlNgrams => "ml.ngrams" = REMOTE_SCALAR([
        ArrayString,
        opt(ArrayInt64).constrained(&NON_NULL_LITERAL),
        opt(String).constrained(&NON_NULL_LITERAL),
    ] -> ArrayString),
    MlNormalizer => "ml.normalizer" = REMOTE_SCALAR(
        [ArrayAny1, opt(Float64).constrained(&NON_NULL_LITERAL)] -> MlNormalized
    ),
    MlOneHotEncoder => "ml.one_hot_encoder" = ML_ANALYTIC([
        String,
        opt(String).constrained(&NON_NULL_LITERAL),
        opt(Int64).constrained(&VOCABULARY_SIZE),
        opt(Int64).constrained(&NON_NEGATIVE_LITERAL),
    ] -> MlSparse) { coerced_argument_check: Some(ml::one_hot_encoder) },
    MlPolynomialExpand => "ml.polynomial_expand" = REMOTE_SCALAR(ML_STRUCT_EXPANSION),
    MlQuantileBucketize => "ml.quantile_bucketize" = ML_ANALYTIC([
        Float64,
        req(Int64).constrained(&ML_QUANTILE_BUCKET_COUNT),
        opt(String).constrained(&NON_NULL_LITERAL),
    ] -> String) { coerced_argument_check: Some(|call| ml::not_constant(call, "first argument")) },
    MlResizeImage => "ml.resize_image" = REMOTE_SCALAR(
        [MlImageFloat64, Int64, Int64, Bool] -> MlImageFloat64;
        [MlImageInt64, Int64, Int64, Bool] -> MlImageInt64
    ),
    MlRobustScaler => "ml.robust_scaler" = ML_ANALYTIC([
        Float64,
        opt(ArrayInt64).constrained(&NON_NULL_LITERAL),
        opt(Bool).constrained(&NON_NULL_LITERAL),
        opt(Bool).constrained(&NON_NULL_LITERAL),
    ] -> Float64) { coerced_argument_check: Some(ml::robust_scaler) },
    MlStandardScaler => "ml.standard_scaler" = ML_ANALYTIC([Float64] -> Float64) { coerced_argument_check: Some(|call| ml::not_constant(call, "input")) },
    MlTfdvValidate => "ml.tfdv_validate" = REMOTE_SCALAR([
        Json,
        Json,
        opt(String).constrained(&NON_NULL_LITERAL),
        opt(Float64).constrained(&PERCENTILE),
        opt(String).constrained(&NON_NULL_LITERAL),
        opt(Float64).constrained(&PERCENTILE),
        opt(String).constrained(&NON_NULL_LITERAL),
        opt(ArrayTfdvThreshold).constrained(&NON_NULL_LITERAL),
    ] -> Json),
    MlTfIdf => "ml.tf_idf" = ML_ANALYTIC(ML_TERM_COUNTS -> MlSparse) { coerced_argument_check: Some(ml::exact_input) },
    NetHost => "net.host" = SCALAR([String] -> String),
    NetIpFromString => "net.ip_from_string" = SCALAR([String] -> Bytes),
    NetIpInNet => "net.ip_in_net" = SCALAR([String, String] -> Bool) {
        script_evaluation: Some(Deferred),
        suggestible: false,
    },
    NetIpNetMask => "net.ip_net_mask" = SCALAR([Int64, Int64] -> Bytes),
    NetIpToString => "net.ip_to_string" = SCALAR([Bytes] -> String),
    NetIpTrunc => "net.ip_trunc" = SCALAR([Bytes, Int64] -> Bytes),
    NetIpv4FromInt64 => "net.ipv4_from_int64" = SCALAR([Int64] -> Bytes),
    NetIpv4ToInt64 => "net.ipv4_to_int64" = SCALAR([Bytes] -> Int64),
    NetPublicSuffix => "net.public_suffix" = SCALAR([String] -> String),
    NetRegDomain => "net.reg_domain" = SCALAR([String] -> String),
    NetSafeIpFromString => "net.safe_ip_from_string" = SCALAR([String] -> Bytes),
    ObjFetchMetadata => "obj.fetch_metadata" = REMOTE_SCALAR(
        [ObjectRef] -> ObjectRef;
        [ArrayObjectRef] -> ArrayObjectRef
    ),
    ObjGetAccessUrl => "obj.get_access_url" = REMOTE_SCALAR(
        [ObjectRef, String] -> Json;
        [ObjectRef, String, Interval] -> Json;
        [ArrayObjectRef, String, opt(Interval)] -> ArrayJson
    ),
    ObjGetReadUrl => "obj.get_read_url" = REMOTE_SCALAR(
        [ObjectRef] -> ObjectReadUrl;
        [ArrayObjectRef] -> ArrayObjectReadUrl
    ),
    ObjMakeRef => "obj.make_ref" = REMOTE_SCALAR(
        [
            pos_named(String, "uri"),
            pos_or_named(String, "authorizer"),
            named_opt(String, "version"),
        ] -> ObjectRef;
        [
            pos_named(String, "uri"),
            pos_or_named(String, "authorizer"),
            named_opt(String, "version"),
            named_opt(Json, "details"),
        ] -> ObjectRef;
        [Json] -> ObjectRef;
        [ObjectRef, String] -> ObjectRef
    ),
    InternalAdd => "$add" = OPERATOR(
        [Int64, Int64] -> Int64;
        [Float64, Float64] -> Float64, FloatingPoint;
        [Numeric, Numeric] -> Numeric, Numeric;
        [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric;
        [Date, Int64] -> Date;
        [Int64, Date] -> Date;
        [Timestamp, Interval] -> Timestamp;
        [Interval, Timestamp] -> Timestamp;
        [Date, Interval] -> Datetime;
        [Interval, Date] -> Datetime;
        [Datetime, Interval] -> Datetime;
        [Interval, Datetime] -> Datetime;
        [Interval, Interval] -> Interval
    ) { sql: Some(&INFIX.named("+")), null_for_null: Known },
    InternalAnd => "$and" = OPERATOR([Bool, rep(Bool)] -> Bool) { sql: Some(&INFIX) },
    InternalArrayAtOffset => "$array_at_offset" = SCALAR([ArrayAny1, Int64] -> Any1) {
        sql: Some(&CALL.named("array[offset()]")),
    },
    InternalArrayAtOrdinal => "$array_at_ordinal" = SCALAR([ArrayAny1, Int64] -> Any1) {
        sql: Some(&CALL.named("array[ordinal()]")),
    },
    InternalBetween => "$between" = COMPARISON([Any1, Any1, Any1] -> Bool) {
        sql: Some(&OPERATOR.render(Render::Between)),
        coerced_argument_check: Some(check::ordering),
    },
    InternalBitwiseAnd => "$bitwise_and" = OPERATOR(BITWISE_BINARY) {
        sql: Some(&INFIX.named("&")),
        null_for_null: Known,
    },
    InternalBitwiseLeftShift => "$bitwise_left_shift" = OPERATOR(BITWISE_SHIFT) {
        sql: Some(&INFIX.named("<<")),
        null_for_null: Known,
    },
    InternalBitwiseNot => "$bitwise_not" = OPERATOR([Int64] -> Int64; [Bytes] -> Bytes) {
        sql: Some(&OPERATOR.named("~").render(Render::PreUnary("~"))),
        null_for_null: Known,
    },
    InternalBitwiseOr => "$bitwise_or" = OPERATOR(BITWISE_BINARY) {
        sql: Some(&INFIX.named("|")),
        null_for_null: Known,
    },
    InternalBitwiseRightShift => "$bitwise_right_shift" = OPERATOR(BITWISE_SHIFT) {
        sql: Some(&INFIX.named(">>")),
        null_for_null: Known,
    },
    InternalBitwiseXor => "$bitwise_xor" = OPERATOR(BITWISE_BINARY) {
        sql: Some(&INFIX.named("^")),
        null_for_null: Known,
    },
    InternalCaseNoValue => "$case_no_value" = SCALAR([rep(Bool), rep(Any1), Any1] -> Any1) {
        sql: Some(&OPERATOR.named("case").no_match(NoMatch::Case)),
        collation: Case { operand: false },
    },
    InternalCaseWithValue => "$case_with_value" = SCALAR([
        req(Any1).constrained(&SUPPORTS_EQUALITY),
        rep(Any1),
        rep(Any2),
        Any2,
    ] -> Any2) {
        sql: Some(&OPERATOR.named("case").no_match(NoMatch::Case)),
        collation: Case { operand: true },
    },
    InternalConcatOp => "$concat_op" = OPERATOR(
        [req(String).concat_coercible(), rep(String).concat_coercible()] -> String;
        [Bytes, rep(Bytes)] -> Bytes;
        [ArrayAny1, rep(ArrayAny1)] -> ArrayAny1;
        [GraphPath, rep(GraphPath)] -> GraphPath
    ) { sql: Some(&INFIX.named("||")), argument_check: Some(check::path_concatenation) },
    InternalCountStar => "$count_star" = AGGREGATE([] -> Int64) { sql: Some(&CALL.named("count(*)")) },
    InternalDifferentialPrivacyApproxCountDistinct => "$differential_privacy_approx_count_distinct" = PRIVATE_AGGREGATE([
        req(Any1).constrained(&SUPPORTS_GROUPING),
        named_opt(DifferentialPrivacyCountDistinctContributionBoundingStrategy, "contribution_bounding_strategy"),
        named_opt(Int64, "max_contributions_per_group"),
    ] -> Int64) { sql: Some(&DIFFERENTIAL_PRIVACY.named("approx_count_distinct")) },
    InternalDifferentialPrivacyApproxQuantiles => "$differential_privacy_approx_quantiles" = PRIVATE_AGGREGATE([
        Float64,
        Int64,
        named_literal(StructFloat64Pair, "contribution_bounds_per_row").required(),
    ] -> ArrayFloat64) { sql: Some(&DIFFERENTIAL_PRIVACY.named("approx_quantiles")) },
    InternalDifferentialPrivacyAvg => "$differential_privacy_avg" = PRIVATE_AGGREGATE(
        [Float64, named_literal(StructFloat64Pair, "contribution_bounds_per_group")] -> Float64;
        [
            Numeric,
            named_literal(StructNumericPair, "contribution_bounds_per_group"),
        ] -> Numeric, Numeric;
        [
            Float64,
            report_format(),
            named_literal(StructFloat64Pair, "contribution_bounds_per_group"),
        ] -> Json
    ) { sql: Some(&DIFFERENTIAL_PRIVACY.named("avg")), unmatched_signatures: 1 },
    InternalDifferentialPrivacyCount => "$differential_privacy_count" = PRIVATE_AGGREGATE(
        [Any2, named_literal(StructInt64Pair, "contribution_bounds_per_group")] -> Int64;
        [
            Any2,
            report_format(),
            named_literal(StructInt64Pair, "contribution_bounds_per_group"),
        ] -> Json
    ) { sql: Some(&DIFFERENTIAL_PRIVACY.named("count")), unmatched_signatures: 1 },
    InternalDifferentialPrivacyCountStar => "$differential_privacy_count_star" = PRIVATE_AGGREGATE(
        [named_literal(StructInt64Pair, "contribution_bounds_per_group")] -> Int64;
        [report_format(), named_literal(StructInt64Pair, "contribution_bounds_per_group")] -> Json
    ) { sql: Some(&DIFFERENTIAL_PRIVACY.named("count(*)")), unmatched_signatures: 1 },
    InternalDifferentialPrivacyPercentileCont => "$differential_privacy_percentile_cont" = PRIVATE_AGGREGATE([
        Float64,
        req(Float64).constrained(&PERCENTILE),
        named_literal(StructFloat64Pair, "contribution_bounds_per_row"),
    ] -> Float64) { sql: Some(&DIFFERENTIAL_PRIVACY.named("percentile_cont")) },
    InternalDifferentialPrivacyStddevPop => "$differential_privacy_stddev_pop" = PRIVATE_AGGREGATE(DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW) {
        sql: Some(&DIFFERENTIAL_PRIVACY.named("stddev_pop")),
    },
    InternalDifferentialPrivacySum => "$differential_privacy_sum" = PRIVATE_AGGREGATE(
        [Int64, named_literal(StructInt64Pair, "contribution_bounds_per_group")] -> Int64;
        [Float64, named_literal(StructFloat64Pair, "contribution_bounds_per_group")] -> Float64;
        [
            Numeric,
            named_literal(StructNumericPair, "contribution_bounds_per_group"),
        ] -> Numeric, Numeric;
        [
            Int64,
            report_format(),
            named_literal(StructInt64Pair, "contribution_bounds_per_group"),
        ] -> Json
    ) { sql: Some(&DIFFERENTIAL_PRIVACY.named("sum")), unmatched_signatures: 1 },
    InternalDifferentialPrivacyVarPop => "$differential_privacy_var_pop" = PRIVATE_AGGREGATE(DIFFERENTIAL_PRIVACY_FLOAT64_PER_ROW) {
        sql: Some(&DIFFERENTIAL_PRIVACY.named("var_pop")),
    },
    InternalDivide => "$divide" = OPERATOR(
        [Float64, Float64] -> Float64;
        [Numeric, Numeric] -> Numeric, Numeric;
        [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric;
        [Interval, Int64] -> Interval
    ) { sql: Some(&INFIX.named("/")), null_for_null: Known },
    InternalEqual => "$equal" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named("=").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::equality),
        null_for_null: Known,
    },
    InternalExtract => "$extract" = OPERATOR(
        [Date, DatePart] -> Int64;
        [Timestamp, DatePart, opt(String)] -> Int64;
        [Datetime, DatePart] -> Int64;
        [Time, DatePart] -> Int64;
        [Interval, DatePart] -> Int64
    ) { sql: Some(&CALL.named("extract").render(Render::Extract(None))), null_for_null: Known },
    InternalExtractDate => "$extract_date" = OPERATOR(
        [Timestamp, opt(String)] -> Date;
        [Datetime] -> Date
    ) {
        sql: Some(&CALL.named("extract").render(Render::Extract(Some("DATE")))),
        null_for_null: Known,
    },
    InternalExtractDatetime => "$extract_datetime" = OPERATOR(
        [Timestamp, opt(String)] -> Datetime
    ) { sql: Some(&CALL.named("extract").render(Render::Extract(Some("DATETIME")))) },
    InternalExtractTime => "$extract_time" = OPERATOR(
        [Timestamp, opt(String)] -> Time;
        [Datetime] -> Time
    ) { sql: Some(&CALL.named("extract").render(Render::Extract(Some("TIME")))) },
    InternalGreater => "$greater" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named(">").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::ordering),
        null_for_null: Known,
    },
    InternalGreaterOrEqual => "$greater_or_equal" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named(">=").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::ordering),
        null_for_null: Known,
    },
    InternalIn => "$in" = COMPARISON([Any1, rep(Any1)] -> Bool) {
        sql: Some(&OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None))),
        coerced_argument_check: Some(check::equality),
    },
    InternalInArray => "$in_array" = COMPARISON([Any1, ArrayAny1] -> Bool) {
        sql: Some(&OPERATOR.named("in unnest").no_match(NoMatch::InlineOverAnArray(None))),
    },
    InternalInterval => "$interval" = SCALAR([Int64, DatePart] -> Interval),
    InternalIsDestNode => "$is_dest_node" = OPERATOR([GraphNode, GraphEdge] -> Bool) {
        sql: Some(&INFIX.named("IS DESTINATION OF")),
    },
    InternalIsDistinctFrom => "$is_distinct_from" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX),
        coerced_argument_check: Some(check::grouping),
    },
    InternalIsFalse => "$is_false" = OPERATOR([Bool] -> Bool) {
        sql: Some(&OPERATOR.render(Render::PostUnary(" IS FALSE"))),
    },
    InternalIsNotDistinctFrom => "$is_not_distinct_from" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX),
        coerced_argument_check: Some(check::grouping),
    },
    InternalIsNull => "$is_null" = OPERATOR([Any1] -> Bool) {
        sql: Some(&OPERATOR.render(Render::PostUnary(" IS NULL"))),
    },
    InternalIsSourceNode => "$is_source_node" = OPERATOR([GraphNode, GraphEdge] -> Bool) {
        sql: Some(&INFIX.named("IS SOURCE OF")),
    },
    InternalIsTrue => "$is_true" = OPERATOR([Bool] -> Bool) {
        sql: Some(&OPERATOR.render(Render::PostUnary(" IS TRUE"))),
    },
    InternalLess => "$less" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named("<").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::ordering),
        null_for_null: Known,
    },
    InternalLessOrEqual => "$less_or_equal" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named("<=").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::ordering),
        null_for_null: Known,
    },
    InternalLike => "$like" = COMPARISON(TEXT_PAIR_TO_BOOL) {
        sql: Some(&INFIX.no_match(NoMatch::Inline)),
        null_for_null: Known,
    },
    InternalLikeAll => "$like_all" = COMPARISON(LIKE_EXPR_LIST) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None))),
    },
    InternalLikeAllArray => "$like_all_array" = COMPARISON(LIKE_EXPR_ARRAY) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.named("like all unnest").no_match(NoMatch::InlineOverAnArray(None))),
    },
    InternalLikeAny => "$like_any" = COMPARISON(LIKE_EXPR_LIST) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.no_match(NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME")))),
    },
    InternalLikeAnyArray => "$like_any_array" = COMPARISON(LIKE_EXPR_ARRAY) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.named("like any unnest").no_match(NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST")))),
    },
    InternalMakeArray => "$make_array" = SCALAR([rep(Any1)] -> ArrayAny1) {
        sql: Some(&CALL.named("array[...]")),
        constant_expression: ArrayLiteralOnly,
        column_default: true,
    },
    InternalMultiply => "$multiply" = OPERATOR(
        [Int64, Int64] -> Int64;
        [Float64, Float64] -> Float64, FloatingPoint;
        [Numeric, Numeric] -> Numeric, Numeric;
        [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric;
        [Interval, Int64] -> Interval;
        [Int64, Interval] -> Interval
    ) { sql: Some(&INFIX.named("*")), null_for_null: Known },
    InternalNot => "$not" = OPERATOR([Bool] -> Bool) {
        sql: Some(&OPERATOR.render(Render::PreUnary("NOT "))),
    },
    InternalNotEqual => "$not_equal" = COMPARISON([Any1, Any1] -> Bool) {
        sql: Some(&INFIX.named("!=").no_match(NoMatch::Inline)),
        coerced_argument_check: Some(check::equality),
        null_for_null: Known,
    },
    InternalNotLikeAll => "$not_like_all" = COMPARISON(LIKE_EXPR_LIST) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.no_match(NoMatch::FirstAgainstTheRest(None))),
    },
    InternalNotLikeAllArray => "$not_like_all_array" = COMPARISON(LIKE_EXPR_ARRAY) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.named("not like all unnest").no_match(NoMatch::InlineOverAnArray(None))),
    },
    InternalNotLikeAny => "$not_like_any" = COMPARISON(LIKE_EXPR_LIST) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.no_match(NoMatch::FirstAgainstTheRest(Some("LIKE ANY|SOME")))),
    },
    InternalNotLikeAnyArray => "$not_like_any_array" = COMPARISON(LIKE_EXPR_ARRAY) {
        constant_expression: StatementOrClause,
        sql: Some(&OPERATOR.named("not like any unnest").no_match(NoMatch::InlineOverAnArray(Some("LIKE ANY|SOME UNNEST")))),
    },
    InternalOr => "$or" = OPERATOR([Bool, rep(Bool)] -> Bool) { sql: Some(&INFIX) },
    InternalPathConcat => "$path_concat" = GRAPH_SCALAR([GraphPath, rep(GraphPath)] -> GraphPath) {
        sql: Some(&INFIX.named("||")),
    },
    InternalSafeArrayAtOffset => "$safe_array_at_offset" = SCALAR([ArrayAny1, Int64] -> Any1) {
        sql: Some(&CALL.named("array[safe_offset()]")),
    },
    InternalSafeArrayAtOrdinal => "$safe_array_at_ordinal" = SCALAR([ArrayAny1, Int64] -> Any1) {
        sql: Some(&CALL.named("array[safe_ordinal()]")),
    },
    InternalSubscript => "$subscript" = OPERATOR([Json, Int64] -> Json; [Json, String] -> Json) {
        sql: Some(&OPERATOR.no_match(NoMatch::Subscript)),
        null_for_null: Known,
    },
    InternalSubtract => "$subtract" = OPERATOR(
        [Int64, Int64] -> Int64;
        [Numeric, Numeric] -> Numeric, Numeric;
        [BigNumeric, BigNumeric] -> BigNumeric, BigNumeric;
        [Float64, Float64] -> Float64, FloatingPoint;
        [Date, Int64] -> Date;
        [Date, Date] -> Interval;
        [Timestamp, Timestamp] -> Interval;
        [Datetime, Datetime] -> Interval;
        [Time, Time] -> Interval;
        [Timestamp, Interval] -> Timestamp;
        [Date, Interval] -> Datetime;
        [Datetime, Interval] -> Datetime;
        [Interval, Interval] -> Interval
    ) { sql: Some(&INFIX.named("-")), null_for_null: Known },
    InternalUnaryMinus => "$unary_minus" = OPERATOR(
        [Int64] -> Int64;
        [Float64] -> Float64;
        [Numeric] -> Numeric, Numeric;
        [BigNumeric] -> BigNumeric, BigNumeric;
        [Interval] -> Interval, Interval
    ) { sql: Some(&OPERATOR.named("-").render(Render::PreUnary("-"))), null_for_null: Known },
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
                assert_eq!(BuiltinFunction::lookup(&[name]), callable);
                let upper = name.to_ascii_uppercase();
                assert_eq!(BuiltinFunction::lookup(&[&upper]), callable);
            }
        }
    }

    #[test]
    fn the_sql_of_every_type_in_a_signature_resolves() {
        for signature in BuiltinFunction::ALL
            .iter()
            .flat_map(|f| f.definition().signatures)
        {
            let params = signature.params.iter().map(|param| param.ty);
            for ty in params.chain([signature.ret]) {
                assert!(!ty.user_facing_name().is_empty());
            }
        }
    }
}
