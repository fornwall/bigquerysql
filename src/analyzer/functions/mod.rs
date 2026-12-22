use crate::ascii::EqIgnoreCase as _;
mod argument_check;
mod argument_set;
mod argument_type;
mod bigquery_builtins;
pub(crate) mod builtins;
mod collation;
mod constraint;
mod format;
mod matcher;
pub(in crate::analyzer) mod message;
pub(crate) mod named;
mod signature;

pub(super) use argument_set::argument_type_set;
pub(crate) use collation::collation_debug;
pub(in crate::analyzer) use collation::{
    annotation_map_debug, array_element_collation, merge_collation,
    reject_sql_argument_annotations, scalar_collation_name,
};
pub(in crate::analyzer) use constraint::remove_wrapping_casts;
pub(super) use message::{
    argument_debug_string, argument_user_facing_name, check_bitwise_same_type,
    check_shift_first_argument, no_matching_signature_for_case, safe_error_mode_not_supported,
    set_member_name, unable_to_coerce,
};
pub(in crate::analyzer) use named::{
    ArgumentName, ArgumentSpans, Misplaced, argument_value, at_argument,
    does_not_exist_in_signature, duplicates_positional_argument, misplaced_argument,
    not_found_in_signature, position_of_name,
};
pub(in crate::analyzer) use signature::{CallInput, accepts_at_most, requires_at_least};
pub(in crate::analyzer) const SAFE_PREFIX: &str = "SAFE";

use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::value::FoldEnv;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::{Collation, Type};

use collation::resolve_call_collations;
use matcher::{Matched, apply, find_signature};
use message::no_matching_signature;
use std::borrow::Cow;
use std::fmt::Write as _;

pub(super) fn resolve_synthetic_call(
    function: BuiltinFunction,
    args: Vec<r::Expr>,
    ret: Type,
    sql_name: &'static str,
    span: Span,
    signature: Option<Vec<r::SignatureArgument>>,
) -> Result<r::Expr> {
    let collation_list = resolve_call_collations(
        function,
        &args,
        &ret,
        || sql_name.to_string(),
        span,
        false,
        None,
    )?;
    let resolved = ResolvedCall {
        function: Function::Builtin(function),
        alias: None,
        signature: match signature {
            None => r::CallSignature::each_argument_required(),
            Some(arguments) => r::CallSignature::of(arguments, &args),
        },
        args,
        ty: ret,
        collation_list,
    };
    Ok(resolved.into_scalar(r::ErrorMode::DefaultErrorMode, Vec::new()))
}

pub(super) fn is_builtin_table_function(name: &str) -> bool {
    r::BuiltinTableValuedFunction::lookup(name).is_some() || name.eq_ignore_case("graph_expand")
}

pub(super) fn function_not_found(
    path: &ast::PathExpression,
    safe_qualifier: Option<&str>,
    span: Span,
) -> Error {
    let name = path.name_strs().join(".").to_ascii_lowercase();
    let suggestion = crate::analyzer::expr::suggestion::closest_function_name(
        &name,
        BuiltinFunction::ALL
            .iter()
            .filter(|function| function.definition().suggestible && !function.is_internal())
            .flat_map(|function| {
                std::iter::once(function.name())
                    .chain(function.definition().aliases.iter().copied())
            }),
    );
    let mut message = format!("Function not found: {}", path.to_sql());
    if let Some(suggestion) = suggestion {
        let _ = match safe_qualifier {
            Some(safe) => write!(message, "; Did you mean {safe}.{suggestion}?"),
            None => write!(message, "; Did you mean {suggestion}?"),
        };
    }
    Error::name_not_found(Some(span), message)
}

/// A call of a builtin whose arguments are resolved.
pub(super) struct Call<'a> {
    pub(super) function: BuiltinFunction,
    /// The name the SQL calls the function by.
    pub(super) source_name: &'a str,
    pub(super) args: Vec<r::Expr>,
    pub(super) arg_spans: ArgumentSpans<'a>,
    pub(super) input: CallInput<'a>,
    pub(super) span: Span,
    pub(super) env: FoldEnv<'a>,
}

impl<'a> Call<'a> {
    /// A call the SQL does not write as one, such as an operator.
    pub(super) fn new(
        function: BuiltinFunction,
        args: Vec<r::Expr>,
        arg_span: &'a dyn Fn(usize) -> Option<Span>,
        span: Span,
        env: FoldEnv<'a>,
    ) -> Self {
        Call {
            function,
            source_name: function.name(),
            args,
            arg_spans: ArgumentSpans::With(arg_span),
            input: CallInput::default(),
            span,
            env,
        }
    }

    /// A call the SQL writes as `call`, with its arguments as `args`.
    pub(super) fn written(
        function: BuiltinFunction,
        call: &'a UnresolvedCall<'_>,
        args: Vec<r::Expr>,
        env: FoldEnv<'a>,
    ) -> Self {
        Call {
            function,
            source_name: &call.name,
            args,
            arg_spans: ArgumentSpans::Source(call.args),
            input: call.args.input(),
            span: call.span,
            env,
        }
    }
}

/// The error for `DISTINCT` in a call of `function` as `name`.
pub(super) fn distinct_on_non_aggregate(function: &Function, name: &str, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "Non-aggregate {} cannot be called with DISTINCT",
            qualified_name(function, name)
        ),
    )
}

/// The error for `OVER` on a call of `function` as `name`.
pub(super) fn over_clause_not_supported(function: &Function, name: &str, span: Span) -> Error {
    Error::invalid_clause(
        Some(span),
        format!(
            "{} does not support an OVER clause",
            capitalized_qualified_name(function, name)
        ),
    )
}

/// `name`, which calls `function`, as errors write it.
pub(super) fn sql_name<'n>(function: &Function, name: &'n str) -> Cow<'n, str> {
    match function {
        Function::Builtin(function) => function.sql_name_as(name).into(),
        Function::UserDefined(_) => name.into(),
    }
}

/// `name`, which calls `function`, after its kind, as in `aggregate function COUNT`.
fn qualified_name(function: &Function, name: &str) -> String {
    let sql = match function {
        Function::Builtin(function) => function.sql(),
        Function::UserDefined(_) => &signature::CALL,
    };
    let qualifier = sql.qualifier(function.kind());
    format!("{qualifier} {}", sql_name(function, name))
}

/// [`qualified_name`] at the start of a sentence.
pub(super) fn capitalized_qualified_name(function: &Function, name: &str) -> String {
    let mut qualified = qualified_name(function, name);
    qualified[..1].make_ascii_uppercase();
    qualified
}

/// A call matched against a signature, with the arguments coerced to it.
pub(super) struct ResolvedCall {
    pub(super) function: Function,
    /// The alias the call names a builtin by, as an index of [`BuiltinFunction::aliases`].
    pub(super) alias: Option<u8>,
    pub(super) args: Vec<r::Expr>,
    pub(super) ty: Type,
    pub(super) signature: r::CallSignature,
    pub(super) collation_list: r::OperationCollation,
}

impl ResolvedCall {
    pub(super) fn into_scalar(
        self,
        error_mode: r::ErrorMode,
        hint_list: Vec<r::ResolvedOption>,
    ) -> r::Expr {
        r::Expr::FunctionCall {
            hint_list,
            function: self.function,
            alias: self.alias,
            args: self.args,
            ty: self.ty,
            error_mode,
            signature: self.signature,
            collation_list: self.collation_list,
        }
    }

    /// The call as an aggregate without modifiers.
    pub(super) fn into_aggregate(
        self,
        distinct: bool,
        error_mode: r::ErrorMode,
    ) -> Box<r::AggregateCall> {
        Box::new(r::AggregateCall {
            hint_list: Vec::new(),
            function: self.function,
            alias: self.alias,
            args: self.args,
            distinct,
            null_handling: r::NullHandlingModifier::DefaultNullHandling,
            where_expr: None,
            having_modifier: None,
            multi_level: None,
            order_by_item_list: Box::default(),
            limit: None,
            ty: self.ty,
            error_mode,
            signature: self.signature,
            collation_list: self.collation_list,
        })
    }

    /// The call as an analytic one without modifiers or a window frame.
    pub(super) fn into_analytic(self, distinct: bool, error_mode: r::ErrorMode) -> r::AnalyticCall {
        r::AnalyticCall {
            hint_list: Vec::new(),
            function: self.function,
            alias: self.alias,
            args: self.args,
            distinct,
            null_handling: r::NullHandlingModifier::DefaultNullHandling,
            where_expr: None,
            window_frame: None,
            ty: self.ty,
            error_mode,
            signature: self.signature,
            collation_list: self.collation_list,
        }
    }
}

/// Rejects a `MEASURE` among the arguments of a call, which only `AGG` takes.
pub(in crate::analyzer) fn reject_measure_arguments(
    args: &[r::Expr],
    arg_spans: &ArgumentSpans<'_>,
    span: Span,
) -> Result<()> {
    match (args.iter()).position(|arg| matches!(arg.ty(), Type::Measure(_))) {
        Some(index) => Err(Error::invalid_clause(
            Some(arg_spans.at(index).unwrap_or(span)),
            "MEASURE-typed arguments are only permitted in the AGG function",
        )),
        None => Ok(()),
    }
}

/// Matches a call of a builtin against its signatures and checks its arguments.
pub(super) fn resolve_call(call: Call<'_>, distinct: bool) -> Result<ResolvedCall> {
    let Call {
        function: b,
        source_name,
        args,
        arg_spans,
        input,
        span,
        env,
    } = call;
    if b != BuiltinFunction::Agg {
        reject_measure_arguments(&args, &arg_spans, span)?;
    }
    named::check_named_arguments(b, &input.names, span)?;
    if let Some(check) = b.definition().argument_check {
        check.check(b, &args, span)?;
    }
    let matched = find_signature(b, &args, &input)
        .map_err(|reasons| no_matching_signature(b, source_name, &args, &reasons, span, &input))?;
    let arg_span: &dyn Fn(usize) -> Option<Span> = &|index| arg_spans.at(index);
    let (coerced, signature) = apply(&matched, args, arg_span, env)?;
    if let Some(check) = b.definition().coerced_argument_check {
        check.check(b, &coerced, span)?;
    }
    let sql_name = || b.sql_name_as(source_name);
    check_matched_argument_constraints(&matched, &coerced, arg_span, span, &sql_name, env, &input)?;
    bigquery_builtins::check(b, &coerced, span)?;
    let ret = matcher::result_type(b, &matched, &coerced, span)?;
    let collation_list = if b == BuiltinFunction::Collate {
        let r::Expr::Literal {
            value: r::Value::String(spec),
            ..
        } = &coerced[1]
        else {
            unreachable!("`ArgumentCheck::Collate` requires a string literal");
        };
        r::OperationCollation::new(Collation::default(), Collation::named(spec))
    } else {
        resolve_call_collations(b, &coerced, &ret, sql_name, span, distinct, Some(&matched))?
    };
    Ok(ResolvedCall {
        function: Function::Builtin(b),
        alias: b.alias_index(source_name),
        args: coerced,
        ty: ret,
        signature,
        collation_list,
    })
}

fn check_matched_argument_constraints(
    matched: &Matched,
    args: &[r::Expr],
    arg_span: &dyn Fn(usize) -> Option<Span>,
    span: Span,
    sql_name: &dyn Fn() -> String,
    env: FoldEnv<'_>,
    input: &CallInput<'_>,
) -> Result<()> {
    let name = |i| input.name(matched.input_index(i)?);
    let at = |i| {
        name(i)
            .map(|name| name.span)
            .or_else(|| arg_span(matched.input_index(i)?))
            .unwrap_or(span)
    };
    let bad = |i| match name(i).and_then(|_| matched.param(i)?.argument_name()) {
        Some(name) => constraint::BadArgument::Named(name),
        None => constraint::BadArgument::At(i),
    };
    for (i, arg) in args.iter().enumerate() {
        if let Some(constraint) = matched.param(i).and_then(|param| param.constraint) {
            constraint.check_argument(arg, bad(i), args.len(), sql_name, at(i))?;
        }
    }
    for (i, arg) in args.iter().enumerate() {
        if let Some(constraint) = matched.param(i).and_then(|param| param.constraint) {
            constraint.check_value(arg, bad(i), args.len(), sql_name, at(i), env)?;
        }
    }
    Ok(())
}

/// Whether a call of `function` with `args` returning `result` matches one of
/// its signatures, or `None` when a signature is not fixed enough to tell.
pub(crate) fn matches_fixed_signature(
    function: BuiltinFunction,
    args: &[r::Expr],
    result: &Type,
) -> Option<bool> {
    let signatures = function.signatures();
    if signatures.is_empty() || function == BuiltinFunction::Error {
        return None;
    }
    let mut matched = false;
    for signature in signatures {
        let argument_type::ArgumentKind::Concrete(return_type) = signature.ret.kind() else {
            return None;
        };
        let mut matches = result.equals(return_type) && args.len() == signature.params.len();
        for (index, param) in signature.params.iter().enumerate() {
            if param.cardinality != crate::function::ArgumentCardinality::Required
                || param.argument_name().is_some()
            {
                return None;
            }
            let argument_type::ArgumentKind::Concrete(ty) = param.ty.kind() else {
                return None;
            };
            matches &= args.get(index).is_some_and(|arg| arg.ty().equals(ty));
        }
        matched |= matches;
    }
    Some(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Type::*;

    const OPERAND: Span = Span { start: 7, end: 8 };

    fn column(ty: Type) -> r::Expr {
        r::Expr::ColumnRef {
            column: r::ResolvedColumn::new(1, "t", "c", ty),
            is_correlated: false,
        }
    }

    fn collated(collation: Collation) -> r::Expr {
        r::Expr::ColumnRef {
            column: r::ResolvedColumn::new_with_collation(1, "t", "c", String, collation),
            is_correlated: false,
        }
    }

    fn literal(value: r::Value, ty: Type, has_explicit_type: bool) -> r::Expr {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type,
            float_literal_id: r::FloatLiteralId::default(),
        }
    }

    fn int(value: i64) -> r::Expr {
        literal(r::Value::Int64(value), Int64, false)
    }

    fn float(value: f64) -> r::Expr {
        literal(r::Value::Float64(value), Float64, false)
    }

    fn string(value: &str) -> r::Expr {
        literal(r::Value::String(value.into()), String, false)
    }

    fn bytes(value: &[u8]) -> r::Expr {
        literal(r::Value::Bytes(value.to_vec()), Bytes, false)
    }

    /// Runs `resolve` on a call of `function` whose operands are all at [`OPERAND`].
    fn with_call<T>(
        function: BuiltinFunction,
        args: Vec<r::Expr>,
        resolve: impl FnOnce(Call<'_>) -> Result<T>,
    ) -> Result<T> {
        let utc = crate::TimeZone::utc();
        let env = FoldEnv::new(&utc, None, None, None);
        let operand_span = |_| Some(OPERAND);
        let span = Span::new(0, 20);
        resolve(Call::new(function, args, &operand_span, span, env))
    }

    fn resolve(function: BuiltinFunction, args: Vec<r::Expr>) -> Result<r::Expr> {
        with_call(function, args, |call| {
            let resolved = resolve_call(call, false)?;
            Ok(resolved.into_scalar(r::ErrorMode::DefaultErrorMode, Vec::new()))
        })
    }

    /// The function, argument types and type of the call, or the message of its error.
    fn outcome(name: &str, args: Vec<r::Expr>) -> std::string::String {
        let function = BuiltinFunction::lookup(&[name]).expect("the test names a builtin");
        match resolve(function, args) {
            Ok(r::Expr::FunctionCall {
                function, args, ty, ..
            }) => {
                let args: Vec<_> = args.iter().map(|arg| arg.ty().to_string()).collect();
                format!("{function}({}) -> {ty}", args.join(", "))
            }
            Ok(other) => panic!("not a scalar call: {other:?}"),
            Err(error) => error.message().to_owned(),
        }
    }

    #[track_caller]
    fn check<const N: usize>(cases: [(&str, Vec<r::Expr>, &str); N]) {
        for (name, args, want) in cases {
            let call = format!("{name} of {args:?}");
            assert_eq!(outcome(name, args), want, "{call}");
        }
    }

    /// Checks that no signature of the function takes the arguments.
    #[track_caller]
    fn check_no_match<const N: usize>(cases: [(&str, Vec<r::Expr>); N]) {
        for (name, args) in cases {
            let outcome = outcome(name, args);
            assert!(
                outcome.starts_with("No matching signature for "),
                "{outcome}"
            );
        }
    }

    #[test]
    fn results_and_operations_carry_the_collation_their_signature_asks_for() {
        use Collation::{UndCi, Unspecified};
        let ci = || collated(UndCi);
        for (function, args, value, operation) in [
            (
                BuiltinFunction::Concat,
                vec![ci(), string("x")],
                UndCi,
                None,
            ),
            (
                BuiltinFunction::Concat,
                vec![string("x"), ci()],
                UndCi,
                None,
            ),
            (BuiltinFunction::Typeof, vec![ci()], Unspecified, None),
            (BuiltinFunction::ToJsonString, vec![ci()], Unspecified, None),
            (
                BuiltinFunction::Format,
                vec![ci(), string("x")],
                UndCi,
                None,
            ),
            (
                BuiltinFunction::Format,
                vec![string("%s"), ci()],
                Unspecified,
                None,
            ),
            (
                BuiltinFunction::InternalEqual,
                vec![ci(), string("x")],
                Unspecified,
                Some(UndCi),
            ),
        ] {
            let call =
                resolve(function, args).unwrap_or_else(|error| panic!("{function:?}: {error:?}"));
            assert_eq!(call.value_collation(), value, "{function:?}");
            let r::Expr::FunctionCall { collation_list, .. } = call else {
                panic!("not a call: {call:?}")
            };
            assert_eq!(
                collation_list.operation(),
                operation.as_ref(),
                "{function:?}"
            );
        }
        for (function, distinct, value) in [
            (BuiltinFunction::Min, false, UndCi),
            (
                BuiltinFunction::ArrayAgg,
                true,
                Collation::Children(vec![UndCi].into()),
            ),
        ] {
            let call = with_call(function, vec![ci()], |call| {
                let resolved = resolve_call(call, distinct)?;
                Ok(resolved.into_aggregate(distinct, r::ErrorMode::DefaultErrorMode))
            })
            .unwrap_or_else(|error| panic!("{function:?}: {error:?}"));
            let operation = call.collation_list.operation().cloned();
            assert_eq!(operation, Some(UndCi), "{function:?}");
            let call = r::Expr::AggregateFunctionCall(call);
            assert_eq!(call.value_collation(), value, "{function:?}");
        }
        check([
            (
                "concat",
                vec![ci(), collated(Collation::named("binary"))],
                "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 \
                 (\"binary\") in function CONCAT is not compatible with other arguments",
            ),
            (
                "regexp_contains",
                vec![ci(), string("x")],
                "Collation is not allowed on argument 1 (\"und:ci\"). Use COLLATE(arg, '') to \
                 remove collation",
            ),
        ]);
    }

    #[test]
    fn concat_casts_its_arguments_to_string() {
        let first_arg = |args| match resolve(BuiltinFunction::Concat, args) {
            Ok(r::Expr::FunctionCall { mut args, .. }) => args.swap_remove(0),
            other => panic!("not a call: {other:?}"),
        };
        let interval =
            r::Value::Interval(crate::encoding::interval::Interval::new(0, 1, 0).unwrap());
        let midnight = r::Value::Datetime(1_577_836_800_000_000);
        let new_year = r::Value::Timestamp(1_577_836_800_000_000);
        let time = r::Value::Time((12 * 3600 + 34 * 60 + 56) * 1_000_000);
        for (value, ty, text) in [
            (r::Value::Int64(1), Int64, "1"),
            (r::Value::Float64(1.5), Float64, "1.5"),
            (r::Value::Float64(1e15), Float64, "1e+15"),
            (r::Value::Float64(-0.0), Float64, "0"),
            (r::Value::Bool(true), Bool, "true"),
            (r::Value::Decimal("1.5".into()), Numeric, "1.5"),
            (r::Value::Decimal("1.5".into()), BigNumeric, "1.5"),
            (r::Value::Date(18262), Date, "2020-01-01"),
            (time, Time, "12:34:56"),
            (midnight, Datetime, "2020-01-01 00:00:00"),
            (new_year, Timestamp, "2020-01-01 00:00:00+00"),
            (interval, Interval, "0-0 1 0:0:0"),
        ] {
            for has_explicit_type in [false, true] {
                let value = literal(value.clone(), ty.clone(), has_explicit_type);
                assert_eq!(
                    first_arg(vec![value, string("a")]),
                    literal(r::Value::String(text.into()), String, has_explicit_type),
                    "CONCAT(<{ty}>, 'a')"
                );
            }
        }
        assert!(matches!(
            first_arg(vec![column(Int64), string("a")]),
            r::Expr::Cast { .. }
        ));
        check([
            (
                "concat",
                vec![int(1), int(2)],
                "concat(STRING, STRING) -> STRING",
            ),
            (
                "concat",
                vec![string("a"), column(Bool)],
                "concat(STRING, STRING) -> STRING",
            ),
            (
                "concat",
                vec![string("a"), bytes(b"b")],
                "No matching signature for function CONCAT\n  \
                 Argument types: STRING, BYTES\n  \
                 Signature: CONCAT(STRING, [STRING, ...])\n    \
                 Argument 2: Unable to coerce type BYTES to expected type STRING\n  \
                 Signature: CONCAT(BYTES, [BYTES, ...])\n    \
                 Argument 1: Unable to coerce type STRING to expected type BYTES",
            ),
        ]);
        check_no_match([
            ("concat", vec![bytes(b"a"), int(1)]),
            ("concat", vec![column(Json), string("a")]),
            ("concat", vec![column(Geography), string("a")]),
            ("starts_with", vec![string("a"), int(1)]),
        ]);
    }

    #[test]
    fn round_lists_eight_signatures_where_trunc_lists_six() {
        let signatures = |name| -> Vec<std::string::String> {
            let message = outcome(name, vec![column(Bool)]);
            let lines = message.lines().map(str::trim);
            lines
                .filter_map(|line| line.strip_prefix("Signature: "))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            signatures("round"),
            [
                "ROUND(FLOAT64)",
                "ROUND(NUMERIC)",
                "ROUND(BIGNUMERIC)",
                "ROUND(FLOAT64, INT64)",
                "ROUND(NUMERIC, INT64)",
                "ROUND(BIGNUMERIC, INT64)",
                "ROUND(NUMERIC, INT64, ROUNDING_MODE)",
                "ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)",
            ]
        );
        assert_eq!(signatures("trunc").len(), 6);
        let round = |ty, mode| vec![column(ty), int(1), string(mode)];
        check([
            (
                "round",
                round(Numeric, "ROUND_HALF_EVEN"),
                "round(NUMERIC, INT64, ROUNDING_MODE) -> NUMERIC",
            ),
            (
                "round",
                round(Numeric, "NOT_A_MODE"),
                "Could not cast literal \"NOT_A_MODE\" to type ROUNDING_MODE",
            ),
        ]);
        check_no_match([("round", round(Bool, "ROUND_HALF_EVEN"))]);
    }

    /// The names, sorted, of the functions a query can name that `select` picks.
    fn names(select: impl Fn(&builtins::Builtin) -> bool) -> std::string::String {
        let mut names: Vec<_> = BuiltinFunction::ALL
            .iter()
            .filter(|function| !function.is_internal() && select(function.definition()))
            .map(|function| function.name())
            .collect();
        names.sort_unstable();
        names.join(" ")
    }

    #[test]
    fn functions_that_do_not_allow_distinct() {
        assert_eq!(
            names(|function| !function.distinct),
            "agg first grouping last max_by min_by percentile_cont percentile_disc"
        );
        assert_eq!(
            names(|function| function.rejects_distinct_by_name),
            "corr covar_pop covar_samp"
        );
    }

    #[test]
    fn functions_with_a_keyword_argument() {
        use crate::analyzer::expr::special_args::SpecialArgument::*;

        for (position, argument, functions) in [
            (
                1,
                Interval,
                "date_add date_sub datetime_add datetime_sub time_add time_sub timestamp_add \
                 timestamp_sub",
            ),
            (
                2,
                DatePart,
                "date_diff datetime_diff time_diff timestamp_diff",
            ),
            (
                1,
                DatePart,
                "date_trunc datetime_trunc last_day time_trunc timestamp_trunc",
            ),
            (2, Interval, "generate_date_array generate_timestamp_array"),
            (1, NormalizeMode, "normalize normalize_and_casefold"),
        ] {
            assert_eq!(
                names(|function| function.special_argument == Some((position, argument))),
                functions
            );
        }
    }

    #[test]
    fn functions_bigquery_answers_are_not_found() {
        for absent in [
            "adddate",
            "subdate",
            "anon_count",
            "anon_sum",
            "anon_avg",
            "anon_var_pop",
            "anon_stddev_pop",
            "anon_percentile_cont",
            "anon_quantiles",
        ] {
            assert_eq!(BuiltinFunction::lookup(&[absent]), None, "{absent}");
        }
    }

    #[test]
    fn numeric_arguments_pick_the_overload_all_of_them_convert_to() {
        let null = || literal(r::Value::Null, Int64, false);
        check([
            (
                "safe_add",
                vec![column(Int64), column(Int64)],
                "safe_add(INT64, INT64) -> INT64",
            ),
            (
                "safe_add",
                vec![column(Float64), column(Int64)],
                "safe_add(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "safe_add",
                vec![column(Numeric), column(Int64)],
                "safe_add(NUMERIC, NUMERIC) -> NUMERIC",
            ),
            (
                "safe_add",
                vec![column(BigNumeric), column(Numeric)],
                "safe_add(BIGNUMERIC, BIGNUMERIC) -> BIGNUMERIC",
            ),
            (
                "safe_add",
                vec![column(Numeric), column(Float64)],
                "safe_add(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "safe_divide",
                vec![column(Int64), column(Int64)],
                "safe_divide(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "div",
                vec![column(Int64), column(Int64)],
                "div(INT64, INT64) -> INT64",
            ),
            (
                "safe_negate",
                vec![column(Float64)],
                "safe_negate(FLOAT64) -> FLOAT64",
            ),
            ("abs", vec![column(Int64)], "abs(INT64) -> INT64"),
            (
                "mod",
                vec![float(1.0), float(2.0)],
                "No matching signature for function MOD\n  \
                 Argument types: FLOAT64, FLOAT64\n  \
                 Signature: MOD(INT64, INT64)\n    \
                 Argument 1: Unable to coerce type FLOAT64 to expected type INT64\n  \
                 Signature: MOD(NUMERIC, NUMERIC)\n    \
                 At least one argument must have NUMERIC type\n  \
                 Signature: MOD(BIGNUMERIC, BIGNUMERIC)\n    \
                 At least one argument must have BigNumeric type",
            ),
            // A FLOAT64 literal converts to NUMERIC, and a FLOAT64 column does not.
            (
                "mod",
                vec![float(1.5), column(Numeric)],
                "mod(NUMERIC, NUMERIC) -> NUMERIC",
            ),
            (
                "mod",
                vec![column(Float64), column(Numeric)],
                "No matching signature for function MOD\n  \
                 Argument types: FLOAT64, NUMERIC\n  \
                 Signature: MOD(INT64, INT64)\n    \
                 Argument 1: Unable to coerce type FLOAT64 to expected type INT64\n  \
                 Signature: MOD(NUMERIC, NUMERIC)\n    \
                 Argument 1: Unable to coerce type FLOAT64 to expected type NUMERIC\n  \
                 Signature: MOD(BIGNUMERIC, BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type FLOAT64 to expected type BIGNUMERIC",
            ),
            ("round", vec![null()], "round(FLOAT64) -> FLOAT64"),
            (
                "POWER",
                vec![column(Float64), column(Float64)],
                "pow(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            ("CEILING", vec![column(Float64)], "ceil(FLOAT64) -> FLOAT64"),
            (
                "Character_Length",
                vec![column(String)],
                "char_length(STRING) -> INT64",
            ),
            ("SIN", vec![column(Float64)], "sin(FLOAT64) -> FLOAT64"),
            ("date", vec![null()], "date(TIMESTAMP) -> DATE"),
            ("datetime", vec![null()], "datetime(TIMESTAMP) -> DATETIME"),
        ]);
    }

    #[test]
    fn an_argument_count_no_signature_takes() {
        check([
            (
                "substr",
                vec![int(1), int(2), int(3), int(4)],
                "No matching signature for function SUBSTR\n  \
                 Argument types: INT64, INT64, INT64, INT64\n  \
                 Signature: SUBSTR(STRING, INT64, [INT64])\n    \
                 Signature accepts at most 3 arguments, found 4 arguments\n  \
                 Signature: SUBSTR(BYTES, INT64, [INT64])\n    \
                 Signature accepts at most 3 arguments, found 4 arguments",
            ),
            (
                "concat",
                vec![],
                "No matching signature for function CONCAT with no arguments\n  \
                 Signature: CONCAT(STRING, [STRING, ...])\n    \
                 Signature requires at least 1 argument, found 0 arguments\n  \
                 Signature: CONCAT(BYTES, [BYTES, ...])\n    \
                 Signature requires at least 1 argument, found 0 arguments",
            ),
            (
                "concat",
                vec![string("a"), string("b"), string("c")],
                "concat(STRING, STRING, STRING) -> STRING",
            ),
            (
                "substr",
                vec![string("abc"), int(1)],
                "substr(STRING, INT64) -> STRING",
            ),
            (
                "substr",
                vec![string("abc"), int(1), int(2)],
                "substr(STRING, INT64, INT64) -> STRING",
            ),
        ]);
        let error = resolve(BuiltinFunction::InternalIn, vec![]).expect_err("IN has an operand");
        assert_eq!(
            error.message(),
            "No matching signature for operator IN with no arguments"
        );
    }

    #[test]
    fn templated_arguments_take_their_common_supertype() {
        check([
            (
                "ifnull",
                vec![int(1), string("a")],
                "No matching signature for function IFNULL\n  \
                 Argument types: INT64, STRING\n  \
                 Signature: IFNULL(T1, T1)\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, STRING}",
            ),
            (
                "coalesce",
                vec![int(1), string("a")],
                "No matching signature for function COALESCE\n  \
                 Argument types: INT64, STRING\n  \
                 Signature: COALESCE([T1, ...])\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, STRING}",
            ),
            (
                "if",
                vec![int(1), int(2), int(3)],
                "No matching signature for function IF\n  \
                 Argument types: INT64, INT64, INT64\n  \
                 Signature: IF(BOOL, T1, T1)\n    \
                 Argument 1: Unable to coerce type INT64 to expected type BOOL",
            ),
            (
                "ifnull",
                vec![column(Int64), column(Float64)],
                "ifnull(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "to_json_string",
                vec![column(Int64)],
                "to_json_string(INT64) -> STRING",
            ),
            (
                "to_json_string",
                vec![int(1), int(2)],
                "No matching signature for function TO_JSON_STRING\n  \
                 Argument types: INT64, INT64\n  \
                 Signature: TO_JSON_STRING(T1, [BOOL])\n    \
                 Argument 2: Unable to coerce type INT64 to expected type BOOL",
            ),
        ]);
    }

    #[test]
    fn date_functions_pick_the_overload_of_their_argument() {
        check([
            (
                "date",
                vec![int(1), int(2), int(3)],
                "date(INT64, INT64, INT64) -> DATE",
            ),
            ("date", vec![column(Date)], "date(DATE) -> DATE"),
            ("date", vec![column(String)], "date(STRING) -> DATE"),
            // A STRING literal converts to TIMESTAMP rather than take the STRING overload.
            (
                "date",
                vec![string("2020-01-01")],
                "date(TIMESTAMP) -> DATE",
            ),
            (
                "format_date",
                vec![string("%Y"), column(Datetime)],
                "format_date(STRING, DATETIME) -> STRING",
            ),
            (
                "format_date",
                vec![string("%Y"), column(Date)],
                "format_date(STRING, DATE) -> STRING",
            ),
            (
                "format_date",
                vec![string("%Y"), column(Timestamp)],
                "format_date(STRING, TIMESTAMP) -> STRING",
            ),
            (
                "format_date",
                vec![string("%Y"), int(3)],
                "No matching signature for function FORMAT_DATE\n  \
                 Argument types: STRING, INT64\n  \
                 Signature: FORMAT_DATE(STRING, DATE)\n    \
                 Argument 2: Unable to coerce type INT64 to expected type DATE\n  \
                 Signature: FORMAT_DATE(STRING, DATETIME)\n    \
                 Argument 2: Unable to coerce type INT64 to expected type DATETIME\n  \
                 Signature: FORMAT_DATE(STRING, TIMESTAMP, [STRING])\n    \
                 Argument 2: Unable to coerce type INT64 to expected type TIMESTAMP",
            ),
            (
                "current_timestamp",
                vec![],
                "current_timestamp() -> TIMESTAMP",
            ),
            (
                "current_timestamp",
                vec![string("UTC")],
                "No matching signature for function CURRENT_TIMESTAMP\n  \
                 Argument types: STRING\n  \
                 Signature: CURRENT_TIMESTAMP()\n    \
                 Signature accepts at most 0 arguments, found 1 argument",
            ),
            ("current_date", vec![], "current_date() -> DATE"),
            (
                "current_date",
                vec![string("UTC")],
                "current_date(STRING) -> DATE",
            ),
        ]);
    }

    #[test]
    fn functions_between_string_and_bytes_take_one_of_them() {
        check([
            ("to_hex", vec![column(Bytes)], "to_hex(BYTES) -> STRING"),
            (
                "from_hex",
                vec![column(String)],
                "from_hex(STRING) -> BYTES",
            ),
            (
                "to_base32",
                vec![column(Bytes)],
                "to_base32(BYTES) -> STRING",
            ),
            (
                "from_base32",
                vec![column(String)],
                "from_base32(STRING) -> BYTES",
            ),
            (
                "to_base64",
                vec![column(Bytes)],
                "to_base64(BYTES) -> STRING",
            ),
            (
                "from_base64",
                vec![column(String)],
                "from_base64(STRING) -> BYTES",
            ),
        ]);
        check_no_match([
            ("to_hex", vec![column(String)]),
            ("from_hex", vec![column(Bytes)]),
            ("to_base32", vec![column(String)]),
            ("from_base32", vec![column(Bytes)]),
            ("to_base64", vec![column(String)]),
            ("from_base64", vec![column(Bytes)]),
        ]);
    }
}
