use crate::ascii::AsciiCase as _;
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
pub use message::is_report_format_error;
pub(super) use message::{
    argument_debug_string, argument_user_facing_name, check_bitwise_same_type,
    check_shift_first_argument, no_matching_signature_for_case, safe_error_mode_not_supported,
    set_member_name, unable_to_coerce,
};
pub(in crate::analyzer) use named::{
    Binding, BoundCall, Misplaced, NamedCall, WrittenName, at_argument,
    bind as bind_named_arguments, bind_to_slot_names, declares_argument_names,
    does_not_exist_in_signature, duplicate_or_trailing_positional, misplaced_argument,
    not_found_in_signature, slot_of_declared_name,
};
pub(in crate::analyzer) use signature::{CallInput, accepts_at_most, requires_at_least};
pub(in crate::analyzer) const SAFE_PREFIX: &str = "SAFE";

use crate::analyzer::value::FoldEnv;
use crate::ascii;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function, FunctionKind, UserDefinedFunction};
use crate::resolved as r;
use crate::types::{Collation, Type};

use collation::resolve_call_collations;
pub(in crate::analyzer) use matcher::unify_any1_arguments;
use matcher::{Matched, apply, find_signature};
use message::no_matching_signature;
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
    Ok(r::Expr::FunctionCall {
        hint_list: Vec::new(),
        function: Function::Builtin(function),
        written_alias: r::WrittenAlias::Canonical,
        signature: match signature {
            None => r::CallSignature::each_argument_required(),
            Some(arguments) => r::CallSignature::of(arguments, &args),
        },
        args,
        ty: ret,
        error_mode: r::ErrorMode::DefaultErrorMode,
        collation_list,
    })
}

fn aggregate_or_over_only_call(name: &str) -> Option<BuiltinFunction> {
    BuiltinFunction::aggregate_call(name).or_else(|| BuiltinFunction::over_only_call(name))
}

pub(super) fn rejects_distinct_by_name(name: &str) -> bool {
    aggregate_or_over_only_call(name)
        .is_some_and(|function| function.definition().rejects_distinct_by_name)
}

pub(super) fn unresolvable_builtin_not_found(function: BuiltinFunction, span: Span) -> Error {
    debug_assert!(
        !function.is_resolvable(),
        "`{}` resolves calls, so a call to it is never reported as an unknown function",
        function.name()
    );
    Error::name_not_found(
        Some(span),
        format!("Function not found: {}", function.name().to_upper()),
    )
}

pub(super) fn is_bigquery_routine(name: &str) -> bool {
    BuiltinFunction::lookup_by_name_or_alias(name).is_some() || is_table_valued_routine(name)
}

pub(super) fn is_table_valued_routine(name: &str) -> bool {
    r::BuiltinTableValuedFunction::lookup(name).is_some() || name.eq_ignore_case("graph_expand")
}

pub(super) fn function_not_found(
    name: &str,
    written_name: &str,
    suggestion_qualifier: Option<&str>,
    span: Span,
) -> Error {
    let lookup_name = ascii::lower(name);
    let suggestion = crate::analyzer::expr::suggestion::closest_function_name(
        lookup_name.as_str(),
        BuiltinFunction::ALL
            .iter()
            .filter(|function| function.definition().suggestible && !function.is_internal())
            .map(|function| function.name()),
    );
    let mut message = format!("Function not found: {written_name}");
    if let Some(suggestion) = suggestion {
        if let Some(qualifier) = suggestion_qualifier {
            let _ = write!(message, "; Did you mean {qualifier}.{suggestion}?");
        } else {
            let _ = write!(message, "; Did you mean {suggestion}?");
        }
    }
    Error::name_not_found(Some(span), message)
}

pub(super) struct Call<'a> {
    pub(super) function: BuiltinFunction,
    pub(super) written_name: &'a str,
    pub(super) args: Vec<r::Expr>,
    pub(super) arg_span: &'a dyn Fn(usize) -> Option<Span>,
    pub(super) span: Span,
    pub(super) env: FoldEnv<'a>,
    pub(super) input: CallInput<'a>,
}

pub(super) fn resolve_builtin_call(call: Call<'_>, error_mode: r::ErrorMode) -> Result<r::Expr> {
    debug_assert!(
        call.function.is_scalar_call(),
        "`{}` is not reached through a scalar call",
        call.function.name()
    );
    resolve_scalar_shaped_call(call, error_mode)
}

fn resolve_scalar_shaped_call(call: Call<'_>, error_mode: r::ErrorMode) -> Result<r::Expr> {
    let m = resolve_call(call, false)?;
    Ok(r::Expr::FunctionCall {
        hint_list: Vec::new(),
        function: m.function,
        written_alias: m.written_alias,
        args: m.args,
        ty: m.ty,
        error_mode,
        signature: m.signature,
        collation_list: m.collation_list,
    })
}

pub(super) fn resolve_aggregate_call(
    call: Call<'_>,
    distinct: bool,
    error_mode: r::ErrorMode,
) -> Result<r::Expr> {
    debug_assert!(
        call.function.is_aggregate_call(),
        "`{}` is not reached through an aggregate call",
        call.function.name()
    );
    let m = resolve_call(call, distinct)?;
    Ok(r::Expr::AggregateFunctionCall(Box::new(r::AggregateCall {
        hint_list: Vec::new(),
        function: m.function,
        written_alias: m.written_alias,
        args: m.args,
        distinct,
        null_handling: r::NullHandlingModifier::DefaultNullHandling,
        where_expr: None,
        having_modifier: None,
        multi_level: None,
        order_by_item_list: Box::default(),
        limit: None,
        ty: m.ty,
        error_mode,
        signature: m.signature,
        collation_list: m.collation_list,
    })))
}

fn sql_and_kind(function: Option<BuiltinFunction>) -> (&'static signature::Sql, FunctionKind) {
    function.map_or((&signature::CALL, FunctionKind::Scalar), |function| {
        (function.sql(), function.kind())
    })
}

pub(super) fn distinct_on_non_aggregate(name: &str, span: Span) -> Error {
    let (sql, kind) = sql_and_kind(
        BuiltinFunction::scalar_call(name)
            .or_else(|| BuiltinFunction::over_only_call(name))
            .or_else(|| BuiltinFunction::operator(name)),
    );
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "Non-aggregate {} {} cannot be called with DISTINCT",
            sql.qualifier(kind),
            sql.sql_name(name)
        ),
    )
}

pub(super) fn over_clause_not_supported(name: &str, span: Span) -> Error {
    let (sql, kind) = sql_and_kind(
        BuiltinFunction::scalar_call(name)
            .or_else(|| BuiltinFunction::aggregate_call(name))
            .or_else(|| BuiltinFunction::operator(name)),
    );
    Error::invalid_clause(
        Some(span),
        format!(
            "{} does not support an OVER clause",
            capitalized_qualified_name(sql, kind, name)
        ),
    )
}

pub(in crate::analyzer) fn capitalized_qualified_sql_name(function: BuiltinFunction) -> String {
    capitalized_qualified_name(function.sql(), function.kind(), function.name())
}

fn capitalized_qualified_name(sql: &signature::Sql, kind: FunctionKind, name: &str) -> String {
    let mut qualified = format!("{} {}", sql.qualifier(kind), sql.sql_name(name));
    qualified[..1].make_ascii_uppercase();
    qualified
}

pub(super) fn analytic_called_without_over(name: &str, span: Span) -> Error {
    let sql = BuiltinFunction::over_only_call(name).map_or(&signature::CALL, BuiltinFunction::sql);
    Error::invalid_clause(
        Some(span),
        format!(
            "Analytic function {} cannot be called without an OVER clause",
            sql.sql_name(name)
        ),
    )
}

pub(super) struct ResolvedCall {
    function: Function,
    written_alias: r::WrittenAlias,
    args: Vec<r::Expr>,
    ty: crate::types::Type,
    signature: r::CallSignature,
    collation_list: r::OperationCollation,
}

impl ResolvedCall {
    pub(super) fn args(&self) -> &[r::Expr] {
        &self.args
    }

    pub(super) fn of_user_defined(
        function: std::sync::Arc<dyn UserDefinedFunction>,
        matched: crate::analyzer::expr::call::UserDefinedMatch,
    ) -> ResolvedCall {
        ResolvedCall {
            function: Function::UserDefined(function),
            written_alias: r::WrittenAlias::Canonical,
            args: matched.args,
            ty: matched.ty,
            signature: matched.signature,
            collation_list: r::OperationCollation::default(),
        }
    }
}

pub(super) fn match_analytic_call(call: Call<'_>, distinct: bool) -> Result<ResolvedCall> {
    debug_assert!(
        call.function.is_aggregate_call()
            || matches!(
                call.function.dispatch(),
                builtins::Dispatch::AnalyticOnly | builtins::Dispatch::AggregateOverOnly
            ),
        "`{}` cannot be called with an OVER clause",
        call.function.name()
    );
    resolve_call(call, distinct)
}

pub(in crate::analyzer) fn reject_measure_arguments(
    function: Option<BuiltinFunction>,
    args: &[r::Expr],
    arg_span: &dyn Fn(usize) -> Option<Span>,
    span: Span,
) -> Result<()> {
    if function != Some(BuiltinFunction::Agg) {
        for (index, arg) in args.iter().enumerate() {
            if matches!(arg.ty(), Type::Measure(_)) {
                return Err(Error::invalid_clause(
                    Some(arg_span(index).unwrap_or(span)),
                    "MEASURE-typed arguments are only permitted in the AGG function",
                ));
            }
        }
    }
    Ok(())
}

fn resolve_call(call: Call<'_>, distinct: bool) -> Result<ResolvedCall> {
    let Call {
        function: b,
        written_name,
        args,
        arg_span,
        span,
        env,
        input,
    } = call;
    reject_measure_arguments(Some(b), &args, arg_span, span)?;
    if let Some(constraint) = b.definition().pre {
        constraint.check(b, &args, span)?;
    }
    let matched = find_signature(b, &args, input)?
        .map_err(|reasons| no_matching_signature(b, written_name, &args, &reasons, span, input))?;
    let (coerced, signature) = apply(&matched, args, arg_span, env)?;
    if let Some(constraint) = b.definition().post {
        constraint.check(b, &coerced, span)?;
    }
    let sql_name = || b.sql().sql_name(written_name);
    check_matched_argument_constraints(&matched, &coerced, arg_span, span, &sql_name, env, input)?;
    if let Some(constraint) = b.definition().final_check {
        constraint.check(b, &coerced, span)?;
    }
    let ret = matcher::result_type(b, &matched, &coerced, span)?;
    let collation_list = if b == BuiltinFunction::Collate {
        let r::Expr::Literal {
            value: r::Value::String(spec),
            ..
        } = &coerced[1]
        else {
            unreachable!("COLLATE's pre-resolution constraint requires a string literal");
        };
        r::OperationCollation::new().with_result(Collation::named(spec))
    } else {
        resolve_call_collations(b, &coerced, &ret, sql_name, span, distinct, Some(&matched))?
    };
    Ok(ResolvedCall {
        function: Function::Builtin(b),
        written_alias: b.written_alias(written_name),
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
    input: CallInput<'_>,
) -> Result<()> {
    let at = |i| {
        let source = matched.input_index(i);
        source
            .and_then(|source| {
                input
                    .named()
                    .and_then(|named| named.slot_span(source))
                    .or_else(|| arg_span(source))
            })
            .unwrap_or(span)
    };
    let bad = |i| match input
        .named()
        .and_then(|named| {
            matched
                .input_index(i)
                .and_then(|source| named.slot_name(source))
        })
        .and_then(|_| matched.param(i)?.argument_name())
    {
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

pub(super) fn finish_analytic_call(
    m: ResolvedCall,
    distinct: bool,
    null_handling: r::NullHandlingModifier,
    window_frame: Option<r::WindowFrame>,
    error_mode: r::ErrorMode,
) -> r::Expr {
    r::Expr::AnalyticFunctionCall(Box::new(r::AnalyticCall {
        hint_list: Vec::new(),
        function: m.function,
        written_alias: m.written_alias,
        args: m.args,
        distinct,
        null_handling,
        where_expr: None,
        window_frame: window_frame.map(Box::new),
        ty: m.ty,
        error_mode,
        signature: m.signature,
        collation_list: m.collation_list,
    }))
}

pub(super) fn resolve_operator(
    b: BuiltinFunction,
    args: Vec<r::Expr>,
    arg_span: &dyn Fn(usize) -> Option<Span>,
    span: Span,
    env: FoldEnv<'_>,
) -> Result<r::Expr> {
    debug_assert!(
        matches!(b.dispatch(), builtins::Dispatch::Operator),
        "`{}` is not an operator",
        b.name()
    );
    resolve_scalar_shaped_call(
        Call {
            function: b,
            written_name: b.name(),
            args,
            arg_span,
            span,
            env,
            input: CallInput::WRITTEN,
        },
        r::ErrorMode::DefaultErrorMode,
    )
}

pub(super) fn no_operand_spans(_: usize) -> Option<Span> {
    None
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
    use crate::types::Type;
    use std::sync::Arc;

    fn env(zone: &crate::TimeZone) -> FoldEnv<'_> {
        FoldEnv::new(zone, None, None, None)
    }

    fn col(ty: Type) -> r::Expr {
        r::Expr::ColumnRef {
            column: r::ResolvedColumn::new(1, "t", "c", ty),
            is_correlated: false,
        }
    }

    fn collated_col(id: usize, collation: Collation) -> r::Expr {
        r::Expr::ColumnRef {
            column: r::ResolvedColumn::new_with_collation(
                id,
                "t",
                format!("c{id}"),
                Type::String,
                collation,
            ),
            is_correlated: false,
        }
    }

    fn lit(value: r::Value, ty: Type, has_explicit_type: bool) -> r::Expr {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type,
            float_literal_id: crate::resolved::FloatLiteralId::default(),
        }
    }

    fn int_lit(v: i64) -> r::Expr {
        lit(r::Value::Int64(v), Type::Int64, false)
    }

    fn str_lit(v: &str) -> r::Expr {
        lit(r::Value::String(v.into()), Type::String, false)
    }

    fn float_lit(v: f64) -> r::Expr {
        lit(r::Value::Float64(v), Type::Float64, false)
    }

    fn bytes_lit(v: &[u8]) -> r::Expr {
        lit(r::Value::Bytes(v.to_vec()), Type::Bytes, false)
    }

    fn resolve(name: &str, args: Vec<r::Expr>) -> Result<r::Expr> {
        let utc = crate::TimeZone::utc();
        resolve_builtin_call(
            Call {
                function: BuiltinFunction::scalar_call(name)
                    .expect("the test names a scalar builtin"),
                written_name: name,
                args,
                arg_span: &|_| None,
                span: Span::new(0, 1),
                env: env(&utc),
                input: CallInput::WRITTEN,
            },
            r::ErrorMode::DefaultErrorMode,
        )
    }

    fn args_of(call: &r::Expr) -> &[r::Expr] {
        match call {
            r::Expr::FunctionCall { args, .. } => args,
            other => panic!("not a call: {other:?}"),
        }
    }

    fn call_shape(function: &Function, args: &[r::Expr], ty: &Type) -> String {
        format!(
            "{function}({}) -> {ty}",
            args.iter()
                .map(|a| a.ty().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn shape(e: &r::Expr) -> String {
        match e {
            r::Expr::FunctionCall {
                function, args, ty, ..
            } => call_shape(function, args, ty),
            r::Expr::AggregateFunctionCall(call) => {
                call_shape(&call.function, &call.args, &call.ty)
            }
            other => panic!("not a call: {other:?}"),
        }
    }

    fn shape_of(name: &str, args: Vec<r::Expr>) -> String {
        shape(&resolve(name, args).unwrap_or_else(|e| panic!("{name} resolves: {e:?}")))
    }

    fn error_message(name: &str, args: Vec<r::Expr>) -> String {
        match resolve(name, args) {
            Err(error) if error.analysis_kind().is_some() => error.message().to_owned(),
            other => panic!("expected an analysis error, got {other:?}"),
        }
    }

    fn unsupported_message(name: &str, args: Vec<r::Expr>) -> String {
        match resolve(name, args) {
            Err(error) if error.is_unsupported() => error.message().to_owned(),
            other => panic!("expected an unsupported error, got {other:?}"),
        }
    }

    fn analysis_message(error: Error) -> String {
        assert!(
            error.analysis_kind().is_some(),
            "expected an analysis error, got {error:?}"
        );
        error.message().to_owned()
    }

    #[test]
    fn default_annotation_propagation_and_operation_collation_are_separate() {
        let propagated = resolve(
            "concat",
            vec![collated_col(1, Collation::UndCi), str_lit("x")],
        )
        .expect("CONCAT propagates its collated input");
        assert_eq!(propagated.value_collation(), Collation::UndCi);
        let r::Expr::FunctionCall { collation_list, .. } = propagated else {
            unreachable!("resolve returns a function call")
        };
        assert_eq!(collation_list.operation(), None);

        let utc = crate::TimeZone::utc();
        let compared = resolve_operator(
            BuiltinFunction::InternalEqual,
            vec![collated_col(1, Collation::UndCi), str_lit("x")],
            &no_operand_spans,
            Span::new(0, 8),
            env(&utc),
        )
        .expect("equality uses the input collation for its operation");
        assert_eq!(compared.value_collation(), Collation::Unspecified);
        let r::Expr::FunctionCall { collation_list, .. } = compared else {
            unreachable!("resolve_operator returns a function call")
        };
        assert_eq!(collation_list.operation(), Some(&Collation::UndCi));
    }

    #[test]
    fn only_the_registered_arguments_propagate_collation_to_the_result() {
        let collated = || collated_col(1, Collation::UndCi);
        for (name, args, expected) in [
            ("typeof", vec![collated()], Collation::Unspecified),
            ("to_json_string", vec![collated()], Collation::Unspecified),
            ("format", vec![collated(), str_lit("x")], Collation::UndCi),
            (
                "format",
                vec![str_lit("%s"), collated()],
                Collation::Unspecified,
            ),
            ("concat", vec![str_lit("x"), collated()], Collation::UndCi),
        ] {
            let call = resolve(name, args).unwrap_or_else(|e| panic!("{name} resolves: {e:?}"));
            assert_eq!(call.value_collation(), expected, "{name}");
        }
    }

    #[test]
    fn the_aggregate_shaped_matcher_checks_argument_and_value_constraints() {
        let utc = crate::TimeZone::utc();
        let at = Span::new(7, 8);
        for (arg, message) in [
            (
                col(Type::Int64),
                "The argument to NTILE must be a literal or query parameter",
            ),
            (int_lit(0), "The argument to NTILE must be at least 1"),
        ] {
            let Err(error) = match_analytic_call(
                Call {
                    function: BuiltinFunction::Ntile,
                    written_name: "ntile",
                    args: vec![arg],
                    arg_span: &|_| Some(at),
                    span: Span::new(0, 20),
                    env: env(&utc),
                    input: CallInput::WRITTEN,
                },
                false,
            ) else {
                panic!("NTILE's constrained argument must be rejected")
            };
            assert!(error.analysis_kind().is_some(), "{error:?}");
            assert_eq!(error.span(), Some(at));
            assert_eq!(error.message(), message);
        }
    }

    #[test]
    fn propagation_conflicts_name_the_incoming_argument() {
        let error = resolve(
            "concat",
            vec![
                collated_col(1, Collation::UndCi),
                collated_col(2, Collation::named("binary")),
            ],
        )
        .expect_err("two different specified collations conflict");
        assert!(error.analysis_kind().is_some(), "{error:?}");
        assert_eq!(error.span(), Some(Span::new(0, 1)));
        assert_eq!(
            error.message(),
            "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 \
             (\"binary\") in function CONCAT is not compatible with other arguments"
        );
    }

    #[test]
    fn aggregate_result_and_operation_collations_follow_signature_options() {
        let utc = crate::TimeZone::utc();
        for (function, name, distinct, value_collation) in [
            (BuiltinFunction::Min, "min", false, Collation::UndCi),
            (
                BuiltinFunction::ArrayAgg,
                "array_agg",
                true,
                Collation::Children(vec![Collation::UndCi].into()),
            ),
        ] {
            let call = resolve_aggregate_call(
                Call {
                    function,
                    written_name: name,
                    args: vec![collated_col(1, Collation::UndCi)],
                    arg_span: &|_| Some(Span::new(4, 5)),
                    span: Span::new(0, 6),
                    env: env(&utc),
                    input: CallInput::WRITTEN,
                },
                distinct,
                r::ErrorMode::DefaultErrorMode,
            )
            .unwrap_or_else(|e| panic!("{name} resolves: {e:?}"));
            assert_eq!(call.value_collation(), value_collation, "{name}");
            assert_eq!(
                call.as_aggregate_call()
                    .expect("aggregate resolution returns an aggregate call")
                    .collation_list
                    .operation(),
                Some(&Collation::UndCi),
                "{name}"
            );
        }
    }

    #[test]
    fn signatures_that_reject_collation_give_the_removal_hint() {
        let error = resolve(
            "regexp_contains",
            vec![collated_col(1, Collation::UndCi), str_lit("x")],
        )
        .expect_err("REGEXP functions reject collated arguments");
        assert_eq!(
            analysis_message(error),
            "Collation is not allowed on argument 1 (\"und:ci\"). Use COLLATE(arg, '') to remove \
             collation"
        );
    }

    #[test]
    fn concat_coerces_the_mixed_types_the_hook_admits_and_no_others() {
        let call = resolve("concat", vec![int_lit(1), int_lit(2)]).expect("BigQuery accepts it");
        assert_eq!(shape(&call), "concat(STRING, STRING) -> STRING");
        assert_eq!(args_of(&call)[0], str_lit("1"));
        assert_eq!(args_of(&call)[1], str_lit("2"));

        let call = resolve("concat", vec![col(Type::Int64), str_lit("a")]).expect("accepted");
        assert_eq!(shape(&call), "concat(STRING, STRING) -> STRING");
        assert!(
            matches!(args_of(&call)[0], r::Expr::Cast { .. }),
            "{:?}",
            args_of(&call)[0]
        );
        assert!(resolve("concat", vec![str_lit("a"), col(Type::Bool)]).is_ok());
        assert_eq!(
            error_message("concat", vec![str_lit("a"), bytes_lit(b"b")]),
            "No matching signature for function CONCAT\n  \
             Argument types: STRING, BYTES\n  \
             Signature: CONCAT(STRING, [STRING, ...])\n    \
             Argument 2: Unable to coerce type BYTES to expected type STRING\n  \
             Signature: CONCAT(BYTES, [BYTES, ...])\n    \
             Argument 1: Unable to coerce type STRING to expected type BYTES"
        );
        assert!(resolve("concat", vec![bytes_lit(b"a"), int_lit(1)]).is_err());
        assert!(resolve("starts_with", vec![str_lit("a"), int_lit(1)]).is_err());

        for (v, image) in [(1.5, "1.5"), (1e15, "1e+15"), (-0.0, "0")] {
            let call = resolve("concat", vec![float_lit(v), str_lit("a")]).expect("accepted");
            assert_eq!(args_of(&call)[0], str_lit(image), "CONCAT({v:?}, 'a')");
        }
        #[rustfmt::skip]
        let cases = [
            (r::Value::Date(18262), Type::Date, "2020-01-01"),
            (r::Value::Timestamp(1_577_836_800 * 1_000_000_000_000), Type::Timestamp, "2020-01-01 00:00:00+00"),
            (r::Value::Time((12 * 3600 + 34 * 60 + 56) * 1_000_000_000), Type::Time, "12:34:56"),
            (r::Value::Datetime { days: 18262, nanos: 0, }, Type::Datetime, "2020-01-01 00:00:00"),
            (r::Value::Interval { months: 0, days: 1, nanos: 0, }, Type::Interval, "0-0 1 0:0:0"),
        ];
        for (value, ty, image) in cases {
            let arg = lit(value, ty.clone(), true);
            let call = resolve("concat", vec![arg, str_lit("a")]).expect("BigQuery accepts it");
            assert_eq!(
                args_of(&call)[0],
                lit(r::Value::String(image.into()), Type::String, true),
                "CONCAT(<{ty}>, 'a')"
            );
        }

        fn after(ty: &Type) -> Option<Type> {
            Some(match ty {
                Type::Int32 => Type::Int64,
                Type::Int64 => Type::Uint32,
                Type::Uint32 => Type::Uint64,
                Type::Uint64 => Type::Bool,
                Type::Bool => Type::Float32,
                Type::Float32 => Type::Float64,
                Type::Float64 => Type::String,
                Type::String => Type::Bytes,
                Type::Bytes => Type::Date,
                Type::Date => Type::DatePart,
                Type::DatePart => Type::NormalizeMode,
                Type::NormalizeMode => Type::Enum(Arc::new(crate::types::EnumType::from_proto(
                    "test.Enum",
                    Vec::new(),
                ))),
                Type::Enum(_) => Type::Array(Arc::new(Type::Int64)),
                Type::Array(_) => Type::Struct(Arc::new(Vec::new())),
                Type::Struct(_) => {
                    Type::Proto(Arc::new(crate::types::ProtoType::new("test.Proto")))
                }
                Type::Proto(_) => Type::Timestamp,
                Type::Timestamp => Type::Time,
                Type::Time => Type::Datetime,
                Type::Datetime => Type::Geography,
                Type::Geography => Type::Numeric,
                Type::Numeric => Type::BigNumeric,
                Type::BigNumeric => Type::Json,
                Type::Json => Type::Interval,
                Type::Interval => Type::Range(Arc::new(Type::Date)),
                Type::Range(_) => Type::GraphElement(Arc::new(graph_element(
                    crate::types::GraphElementKind::Node,
                ))),
                Type::GraphElement(_) => Type::Uuid,
                Type::Uuid => Type::GraphPath(Arc::new(crate::types::GraphPathType::new(
                    Arc::new(graph_element(crate::types::GraphElementKind::Node)),
                    Arc::new(graph_element(crate::types::GraphElementKind::Edge)),
                ))),
                Type::GraphPath(_) => {
                    Type::Measure(Arc::new(crate::types::MeasureType::new(Type::Int64)))
                }
                Type::Measure(_) => return None,
            })
        }
        fn graph_element(kind: crate::types::GraphElementKind) -> crate::types::GraphElementType {
            crate::types::GraphElementType::new(["g"], kind, Vec::new())
        }
        let mut admitted = 0;
        for ty in std::iter::successors(Some(Type::Int32), after) {
            if !super::signature::concat_coerces_from(&ty) {
                continue;
            }
            admitted += 1;
            let value = match &ty {
                Type::Bool => r::Value::Bool(true),
                Type::Int64 => r::Value::Int64(1),
                Type::Float64 => r::Value::Float64(1.5),
                Type::Numeric | Type::BigNumeric => r::Value::Decimal("1.5".into()),
                Type::Date => r::Value::Date(18262),
                Type::Time => r::Value::Time(0),
                Type::Datetime => r::Value::Datetime {
                    days: 18262,
                    nanos: 0,
                },
                Type::Timestamp => r::Value::Timestamp(0),
                Type::Interval => r::Value::Interval {
                    months: 0,
                    days: 1,
                    nanos: 0,
                },
                other => {
                    assert!(
                        matches!(
                            other,
                            Type::Int32 | Type::Uint32 | Type::Uint64 | Type::Float32
                        ),
                        "{other} joined the hook's set and owes this walk a literal"
                    );
                    continue;
                }
            };
            let call = resolve("concat", vec![lit(value, ty.clone(), true), str_lit("a")])
                .unwrap_or_else(|e| panic!("CONCAT(<{ty}>, 'a'): {e:?}"));
            assert!(
                matches!(&args_of(&call)[0], r::Expr::Literal { ty, .. } if *ty == Type::String),
                "CONCAT(<{ty}>, 'a') left {:?}",
                args_of(&call)[0]
            );
        }
        assert_eq!(admitted, 14, "the hook's set is 14 of `Type`'s variants");
    }

    #[test]
    fn round_lists_eight_signatures_where_trunc_lists_six() {
        let signature_lines = |message: &str| {
            message
                .lines()
                .filter(|l| l.trim_start().starts_with("Signature: "))
                .map(|l| l.trim().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            signature_lines(&error_message("round", vec![col(Type::Bool)])),
            [
                "Signature: ROUND(FLOAT64)",
                "Signature: ROUND(NUMERIC)",
                "Signature: ROUND(BIGNUMERIC)",
                "Signature: ROUND(FLOAT64, INT64)",
                "Signature: ROUND(NUMERIC, INT64)",
                "Signature: ROUND(BIGNUMERIC, INT64)",
                "Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)",
                "Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)",
            ]
        );
        assert_eq!(
            signature_lines(&error_message("trunc", vec![col(Type::Bool)])).len(),
            6
        );
        assert_eq!(
            shape_of(
                "round",
                vec![col(Type::Numeric), int_lit(1), str_lit("ROUND_HALF_EVEN")]
            ),
            "round(NUMERIC, INT64, ROUNDING_MODE) -> NUMERIC",
            "the STRING literal coerces into the opaque enum"
        );
        assert!(
            unsupported_message(
                "round",
                vec![col(Type::Numeric), int_lit(1), str_lit("NOT_A_MODE")]
            )
            .contains(r#"Could not cast literal "NOT_A_MODE" to type ROUNDING_MODE"#),
            "a name the enum does not hold is the positioned coercion failure this crate cannot \
             place, reported as unsupported"
        );
        assert!(
            error_message(
                "round",
                vec![col(Type::Bool), int_lit(1), str_lit("ROUND_HALF_EVEN")]
            )
            .starts_with("No matching signature for function ROUND")
        );
    }

    #[test]
    fn a_float_literal_reaches_a_decimal_parameter_where_a_column_does_not() {
        assert_eq!(
            error_message("mod", vec![float_lit(1.0), float_lit(2.0)]),
            "No matching signature for function MOD\n  \
             Argument types: FLOAT64, FLOAT64\n  \
             Signature: MOD(INT64, INT64)\n    \
             Argument 1: Unable to coerce type FLOAT64 to expected type INT64\n  \
             Signature: MOD(NUMERIC, NUMERIC)\n    \
             At least one argument must have NUMERIC type\n  \
             Signature: MOD(BIGNUMERIC, BIGNUMERIC)\n    \
             At least one argument must have BigNumeric type"
        );
        assert_eq!(
            shape_of("mod", vec![float_lit(1.5), col(Type::Numeric)]),
            "mod(NUMERIC, NUMERIC) -> NUMERIC",
            "`SELECT MOD(1.5, CAST(2 AS NUMERIC))` is accepted by BigQuery (dry run, \
             2026-08-04), where `SELECT MOD(1.5, 2.5)` is the listing above"
        );
        assert!(
            error_message("mod", vec![col(Type::Float64), col(Type::Numeric)])
                .contains("Argument 1: Unable to coerce type FLOAT64 to expected type NUMERIC")
        );
    }

    #[test]
    fn an_untyped_null_ties_every_overload_and_registration_order_decides() {
        let null = || lit(r::Value::Null, Type::Int64, false);
        for (name, want) in [
            ("date", "date(TIMESTAMP) -> DATE"),
            ("datetime", "datetime(TIMESTAMP) -> DATETIME"),
            ("round", "round(FLOAT64) -> FLOAT64"),
        ] {
            assert_eq!(shape_of(name, vec![null()]), want);
        }
    }

    #[test]
    fn only_the_registered_exception_rows_reject_the_distinct_modifier() {
        use BuiltinFunction as B;
        for rejects in [
            B::Agg,
            B::Grouping,
            B::PercentileCont,
            B::PercentileDisc,
            B::First,
            B::Last,
        ] {
            assert!(
                !rejects.definition().distinct,
                "{} should reject DISTINCT",
                rejects.name()
            );
        }
        for named in ["corr", "covar_pop", "covar_samp"] {
            assert!(
                rejects_distinct_by_name(named),
                "{named} rejects DISTINCT through the by-name rule, which is why it is not \
                 also a supports_distinct_modifier exception: the two rules carry different \
                 BigQuery sentences"
            );
        }

        for allows in [
            B::Corr,
            B::CovarPop,
            B::CovarSamp,
            B::Sum,
            B::Count,
            B::InternalCountStar,
            B::AnyValue,
            B::StddevSamp,
            B::Rank,
            B::RowNumber,
        ] {
            assert!(
                allows.definition().distinct,
                "{} should allow the DISTINCT modifier",
                allows.name()
            );
        }
        for absent in [
            "anon_count",
            "anon_sum",
            "anon_avg",
            "anon_var_pop",
            "anon_stddev_pop",
            "anon_percentile_cont",
            "anon_quantiles",
        ] {
            assert!(
                BuiltinFunction::aggregate_call(absent).is_none()
                    && BuiltinFunction::over_only_call(absent).is_none(),
                "{absent} is registered and needs a supports_distinct_modifier verdict"
            );
        }
    }

    #[test]
    fn the_registry_names_every_row_whose_argument_is_parsed_as_a_keyword() {
        use crate::analyzer::expr::special_args::SpecialArgumentFamily as Family;

        let rows = |family: Family| {
            let mut names = BuiltinFunction::ALL
                .iter()
                .filter(|builtin| builtin.definition().special_args == Some(family))
                .map(|builtin| builtin.name())
                .collect::<Vec<_>>();
            names.sort_unstable();
            names
        };

        assert_eq!(
            rows(Family::DateAdd),
            [
                "date_add",
                "date_sub",
                "datetime_add",
                "datetime_sub",
                "time_add",
                "time_sub",
                "timestamp_add",
                "timestamp_sub"
            ]
        );
        assert_eq!(
            rows(Family::DateDiff),
            ["date_diff", "datetime_diff", "time_diff", "timestamp_diff"]
        );
        assert_eq!(
            rows(Family::DateTrunc),
            [
                "date_trunc",
                "datetime_trunc",
                "last_day",
                "time_trunc",
                "timestamp_trunc"
            ]
        );
        assert_eq!(
            rows(Family::GenerateChronoArray),
            ["generate_date_array", "generate_timestamp_array"]
        );
        assert_eq!(
            rows(Family::StringNormalize),
            ["normalize", "normalize_and_casefold"]
        );

        for absent in ["adddate", "subdate"] {
            assert!(
                BuiltinFunction::lookup_by_name_or_alias(absent).is_none(),
                "BigQuery answers `Function not found: {} [at 1:8]` to \
                 SELECT {}(DATE '2020-01-01', INTERVAL 1 DAY), so this name must not become \
                 a registry row without its own measurement",
                absent.to_ascii_uppercase(),
                absent.to_ascii_uppercase()
            );
        }
    }

    #[test]
    fn a_numeric_constraint_prunes_the_wider_overloads() {
        let cases: &[(&str, &[Type], &str)] = &[
            (
                "safe_add",
                &[Type::Int32, Type::Int64],
                "safe_add(INT64, INT64) -> INT64",
            ),
            (
                "safe_add",
                &[Type::Float64, Type::Int64],
                "safe_add(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "safe_add",
                &[Type::Numeric, Type::Int64],
                "safe_add(NUMERIC, NUMERIC) -> NUMERIC",
            ),
            (
                "safe_add",
                &[Type::BigNumeric, Type::Numeric],
                "safe_add(BIGNUMERIC, BIGNUMERIC) -> BIGNUMERIC",
            ),
            (
                "safe_add",
                &[Type::Numeric, Type::Float64],
                "safe_add(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "safe_divide",
                &[Type::Int64, Type::Int64],
                "safe_divide(FLOAT64, FLOAT64) -> FLOAT64",
            ),
            (
                "div",
                &[Type::Int64, Type::Int64],
                "div(INT64, INT64) -> INT64",
            ),
        ];
        for (name, arg_types, want) in cases {
            let args = arg_types.iter().cloned().map(col).collect();
            assert_eq!(shape_of(name, args), *want);
        }
        assert!(resolve("safe_add", vec![col(Type::Uint64), col(Type::Uint64)]).is_err());
    }

    #[test]
    fn safe_negate_does_not_coerce_its_argument() {
        assert_eq!(
            shape_of("safe_negate", vec![col(Type::Float64)]),
            "safe_negate(FLOAT64) -> FLOAT64"
        );
        assert!(resolve("safe_negate", vec![col(Type::Int32)]).is_err());
        assert!(resolve("safe_negate", vec![col(Type::Uint64)]).is_err());
        assert_eq!(
            shape_of("abs", vec![col(Type::Int32)]),
            "abs(INT64) -> INT64"
        );
    }

    #[test]
    fn the_rejection_lists_every_visible_overload_with_its_own_reason() {
        assert_eq!(
            error_message("safe_add", vec![col(Type::Int32), col(Type::Uint64)]),
            "No matching signature for function SAFE_ADD\n  \
             Argument types: INT32, UINT64\n  \
             Signature: SAFE_ADD(INT64, INT64)\n    \
             Argument 2: Unable to coerce type UINT64 to expected type INT64\n  \
             Signature: SAFE_ADD(FLOAT64, FLOAT64)\n    \
             At least one argument must have a floating point type\n  \
             Signature: SAFE_ADD(NUMERIC, NUMERIC)\n    \
             At least one argument must have NUMERIC type\n  \
             Signature: SAFE_ADD(BIGNUMERIC, BIGNUMERIC)\n    \
             At least one argument must have BigNumeric type"
        );
    }

    #[test]
    fn arity_is_upstreams_rule_and_its_wording() {
        assert_eq!(
            error_message(
                "substr",
                vec![int_lit(1), int_lit(2), int_lit(3), int_lit(4)]
            ),
            "No matching signature for function SUBSTR\n  \
             Argument types: INT64, INT64, INT64, INT64\n  \
             Signature: SUBSTR(STRING, INT64, [INT64])\n    \
             Signature accepts at most 3 arguments, found 4 arguments\n  \
             Signature: SUBSTR(BYTES, INT64, [INT64])\n    \
             Signature accepts at most 3 arguments, found 4 arguments"
        );
        assert_eq!(
            error_message("concat", vec![]),
            "No matching signature for function CONCAT with no arguments\n  \
             Signature: CONCAT(STRING, [STRING, ...])\n    \
             Signature requires at least 1 argument, found 0 arguments\n  \
             Signature: CONCAT(BYTES, [BYTES, ...])\n    \
             Signature requires at least 1 argument, found 0 arguments"
        );
        assert_eq!(
            shape_of("concat", vec![str_lit("a"), str_lit("b"), str_lit("c")]),
            "concat(STRING, STRING, STRING) -> STRING"
        );
        assert_eq!(
            shape_of("substr", vec![str_lit("abc"), int_lit(1)]),
            "substr(STRING, INT64) -> STRING"
        );
        assert_eq!(
            shape_of("substr", vec![str_lit("abc"), int_lit(1), int_lit(2)]),
            "substr(STRING, INT64, INT64) -> STRING"
        );
    }

    #[test]
    fn zero_argument_in_reaches_the_generic_no_match_message() {
        let utc = crate::TimeZone::utc();
        let error = resolve_operator(
            BuiltinFunction::InternalIn,
            vec![],
            &no_operand_spans,
            Span::new(0, 1),
            env(&utc),
        )
        .expect_err("the IN signature requires a left operand");
        assert_eq!(
            analysis_message(error),
            "No matching signature for operator IN with no arguments"
        );
    }

    #[test]
    fn a_templated_mismatch_names_the_slot_and_its_inputs() {
        assert_eq!(
            error_message("ifnull", vec![int_lit(1), str_lit("a")]),
            "No matching signature for function IFNULL\n  \
             Argument types: INT64, STRING\n  \
             Signature: IFNULL(T1, T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, STRING}"
        );
        assert_eq!(
            error_message("coalesce", vec![int_lit(1), str_lit("a")]),
            "No matching signature for function COALESCE\n  \
             Argument types: INT64, STRING\n  \
             Signature: COALESCE([T1, ...])\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, STRING}"
        );
        assert_eq!(
            error_message("if", vec![int_lit(1), int_lit(2), int_lit(3)]),
            "No matching signature for function IF\n  \
             Argument types: INT64, INT64, INT64\n  \
             Signature: IF(BOOL, T1, T1)\n    \
             Argument 1: Unable to coerce type INT64 to expected type BOOL"
        );
    }

    #[test]
    fn a_templated_slot_binds_the_common_supertype() {
        assert_eq!(
            shape_of("ifnull", vec![col(Type::Int64), col(Type::Float64)]),
            "ifnull(FLOAT64, FLOAT64) -> FLOAT64"
        );
        assert_eq!(
            shape_of("coalesce", vec![col(Type::Int32), col(Type::Int64)]),
            "coalesce(INT64, INT64) -> INT64"
        );
    }

    #[test]
    fn an_alias_carries_its_primary_name() {
        #[rustfmt::skip]
        let cases = [
            ("POWER", vec![col(Type::Float64), col(Type::Float64)], "pow(FLOAT64, FLOAT64) -> FLOAT64"),
            ("CEILING", vec![col(Type::Float64)], "ceil(FLOAT64) -> FLOAT64"),
            ("Character_Length", vec![col(Type::String)], "char_length(STRING) -> INT64"),
            ("SIN", vec![col(Type::Float64)], "sin(FLOAT64) -> FLOAT64"),
        ];
        for (written, args, want) in cases {
            assert_eq!(shape_of(written, args), want);
        }
    }

    #[test]
    fn an_aggregate_rejection_names_its_mode() {
        let utc = crate::TimeZone::utc();
        let err = resolve_aggregate_call(
            Call {
                function: BuiltinFunction::Sum,
                written_name: "sum",
                args: vec![str_lit("a")],
                arg_span: &|_| Some(Span::new(0, 1)),
                span: Span::new(0, 1),
                env: env(&utc),
                input: CallInput::WRITTEN,
            },
            false,
            r::ErrorMode::DefaultErrorMode,
        )
        .expect_err("STRING is not summable");
        assert_eq!(
            analysis_message(err),
            "No matching signature for aggregate function SUM\n  \
             Argument types: STRING\n  \
             Signature: SUM(INT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: SUM(FLOAT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: SUM(NUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: SUM(BIGNUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: SUM(INTERVAL)\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL"
        );
    }

    #[test]
    fn the_temporal_overloads_are_upstreams_and_not_a_widening() {
        #[rustfmt::skip]
        let cases = [
            ("date", vec![int_lit(1), int_lit(2), int_lit(3)], "date(INT64, INT64, INT64) -> DATE"),
            ("date", vec![col(Type::Date)], "date(DATE) -> DATE"),
            ("format_date", vec![str_lit("%Y"), col(Type::Datetime)], "format_date(STRING, DATETIME) -> STRING"),
            ("format_date", vec![str_lit("%Y"), col(Type::Date)], "format_date(STRING, DATE) -> STRING"),
            ("current_timestamp", vec![], "current_timestamp() -> TIMESTAMP"),
            ("current_date", vec![], "current_date() -> DATE"),
            ("current_date", vec![str_lit("UTC")], "current_date(STRING) -> DATE"),
        ];
        for (name, args, want) in cases {
            assert_eq!(shape_of(name, args), want);
        }
        assert_eq!(
            error_message("current_timestamp", vec![str_lit("UTC")]),
            "No matching signature for function CURRENT_TIMESTAMP\n  \
             Argument types: STRING\n  \
             Signature: CURRENT_TIMESTAMP()\n    \
             Signature accepts at most 0 arguments, found 1 argument"
        );
        assert_eq!(
            error_message("format_date", vec![str_lit("%Y"), int_lit(3)]),
            "No matching signature for function FORMAT_DATE\n  \
             Argument types: STRING, INT64\n  \
             Signature: FORMAT_DATE(STRING, DATE)\n    \
             Argument 2: Unable to coerce type INT64 to expected type DATE\n  \
             Signature: FORMAT_DATE(STRING, DATETIME)\n    \
             Argument 2: Unable to coerce type INT64 to expected type DATETIME\n  \
             Signature: FORMAT_DATE(STRING, TIMESTAMP, [STRING])\n    \
             Argument 2: Unable to coerce type INT64 to expected type TIMESTAMP"
        );
    }

    #[test]
    fn a_string_literal_does_not_take_the_string_overload() {
        assert_eq!(
            shape_of("date", vec![str_lit("2020-01-01")]),
            "date(TIMESTAMP) -> DATE",
            "a STRING literal coerces into the TIMESTAMP overload rather than binding the \
             STRING one, which is what `googlesql-frontend` builds for \
             `SELECT DATE('2020-01-01')`"
        );
        assert_eq!(
            shape_of("date", vec![col(Type::String)]),
            "date(STRING) -> DATE"
        );
        assert_eq!(
            shape_of("format_date", vec![str_lit("%Y"), col(Type::Timestamp)]),
            "format_date(STRING, TIMESTAMP) -> STRING"
        );
    }

    #[test]
    fn the_conversion_family_keeps_its_direction() {
        for (name, arg, want) in [
            ("to_hex", Type::Bytes, "to_hex(BYTES) -> STRING"),
            ("from_hex", Type::String, "from_hex(STRING) -> BYTES"),
            ("to_base32", Type::Bytes, "to_base32(BYTES) -> STRING"),
            ("from_base32", Type::String, "from_base32(STRING) -> BYTES"),
            ("to_base64", Type::Bytes, "to_base64(BYTES) -> STRING"),
            ("from_base64", Type::String, "from_base64(STRING) -> BYTES"),
        ] {
            let other = if arg == Type::Bytes {
                Type::String
            } else {
                Type::Bytes
            };
            assert_eq!(shape_of(name, vec![col(arg)]), want);
            assert!(resolve(name, vec![col(other)]).is_err(), "{name}");
        }
        assert_eq!(
            shape_of("to_json_string", vec![col(Type::Int64)]),
            "to_json_string(INT64) -> STRING"
        );
        assert_eq!(
            error_message("to_json_string", vec![int_lit(1), int_lit(2)]),
            "No matching signature for function TO_JSON_STRING\n  \
             Argument types: INT64, INT64\n  \
             Signature: TO_JSON_STRING(T1, [BOOL])\n    \
             Argument 2: Unable to coerce type INT64 to expected type BOOL"
        );
    }
}
