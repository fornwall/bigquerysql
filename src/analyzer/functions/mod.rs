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
pub(crate) mod message;
pub(crate) mod named;
pub(super) mod regexp_groups;
mod signature;

pub(super) use argument_set::argument_type_set;
pub(crate) use builtins::FPE_KEY_TYPE;
pub(crate) use collation::collation_debug;
pub(crate) use collation::{
    annotation_map_debug, merge_collation, reject_sql_argument_annotations, scalar_collation_name,
};
pub(crate) use constraint::remove_wrapping_casts;
pub(super) use message::{
    argument_debug_string, argument_user_facing_name, check_bitwise_same_type,
    check_shift_first_argument, no_matching_signature_for_case, safe_error_mode_not_supported,
    set_member_name, unable_to_coerce,
};
pub(crate) use named::{
    ArgumentName, ArgumentSpans, Misplaced, argument_value, at_argument,
    does_not_exist_in_signature, duplicates_positional_argument, misplaced_argument,
    not_found_in_signature, position_of_name,
};
pub(crate) use signature::{CallInput, SpecialArgument, accepts_at_most, requires_at_least};
pub(crate) const SAFE_PREFIX: &str = "SAFE";

use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::expr::suggestion::{closest_function_name, closest_name};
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

fn names_of_builtins(
    is_suggested: impl Fn(BuiltinFunction) -> bool,
) -> impl Iterator<Item = &'static str> {
    BuiltinFunction::ALL
        .iter()
        .filter(move |function| !function.is_internal() && is_suggested(**function))
        .flat_map(|function| {
            std::iter::once(function.name()).chain(function.definition().aliases.iter().copied())
        })
}

/// What an expression that is evaluated before the analysis suggests for `path`. It looks only
/// among the names with the same qualifier, but in all of these, and allows other distances than
/// a query does.
fn closest_name_before_analysis(path: &ast::PathExpression) -> Option<&'static str> {
    let written = path.name_strs();
    let (last, qualifier) = written.split_last()?;
    let last = last.to_ascii_lowercase();
    let qualifier = qualifier.join(".");
    let split = |name: &'static str| name.rsplit_once('.').unwrap_or(("", name));
    let names = || {
        names_of_builtins(BuiltinFunction::is_found_before_analysis)
            .filter(|name| split(name).0.eq_ignore_case(&qualifier))
    };
    let closest = closest_name(&last, names().map(|name| split(name).1))?;
    names().find(|name| split(name).1 == closest)
}

pub(super) fn function_not_found(
    path: &ast::PathExpression,
    safe_qualifier: Option<&str>,
    span: Span,
    before_analysis: bool,
) -> Error {
    let suggestion = if before_analysis {
        closest_name_before_analysis(path)
    } else {
        closest_function_name(
            &path.names.join(".").to_ascii_lowercase(),
            names_of_builtins(|function| function.definition().suggestible),
        )
    };
    let mut message = format!("Function not found: {}", path.to_sql());
    if let Some(suggestion) = suggestion {
        let _ = match safe_qualifier {
            Some(safe) => write!(message, "; Did you mean {safe}.{suggestion}?"),
            None => write!(message, "; Did you mean {suggestion}?"),
        };
    }
    Error::name_not_found(span, message)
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
    invalid!(
        span,
        "Non-aggregate {} cannot be called with DISTINCT",
        qualified_name(function, name)
    )
}

/// The error for `OVER` on a call of `function` as `name`.
pub(super) fn over_clause_not_supported(function: &Function, name: &str, span: Span) -> Error {
    invalid!(
        span,
        "{} does not support an OVER clause",
        capitalized_qualified_name(function, name)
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
pub(super) fn qualified_name(function: &Function, name: &str) -> String {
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
pub(crate) fn reject_measure_arguments(
    args: &[r::Expr],
    arg_spans: &ArgumentSpans<'_>,
    span: Span,
) -> Result<()> {
    match (args.iter()).position(|arg| matches!(arg.ty(), Type::Measure(_))) {
        Some(index) => Err(invalid!(
            arg_spans.at(index).unwrap_or(span),
            "MEASURE-typed arguments are only permitted in the AGG function"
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
    bigquery_builtins::check_generative(b, &matched, &coerced, span)?;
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
