use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::functions::{self, ArgumentSpans, SpecialArgument, argument_value};
use crate::analyzer::types::{NORMALIZE_MODE, add_cast_or_convert_literal, implicitly_coerces_to};
use crate::analyzer::{Analyzer, Scope};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

/// Whether `call`, of `function`, is `COUNT(*)`, which takes no DISTINCT.
pub(super) fn is_count_star(function: BuiltinFunction, call: &UnresolvedCall<'_>) -> Result<bool> {
    if function != BuiltinFunction::Count || call.args.len() != 1 || !call.args.starts_with_star() {
        return Ok(false);
    }
    if call.distinct {
        reject!(call.span, "COUNT(*) cannot be used with DISTINCT");
    }
    Ok(true)
}

/// Makes a call of `COUNT(*)` one of its own function, and returns the function `call` is of.
pub(crate) fn rewrite_count_star(
    function: BuiltinFunction,
    call: &mut UnresolvedCall<'_>,
) -> Result<BuiltinFunction> {
    if !is_count_star(function, call)? {
        return Ok(function);
    }
    call.name = BuiltinFunction::InternalCountStar.name().into();
    call.args = CallArguments::default();
    Ok(BuiltinFunction::InternalCountStar)
}

/// Rejects `DISTINCT` in a call of an aggregate of two values, by its name and so before its
/// arguments are resolved.
pub(crate) fn reject_distinct_on_binary_stats(
    name: &ast::PathExpression,
    distinct: bool,
    span: Span,
) -> Result<()> {
    use BuiltinFunction::{Corr, CovarPop, CovarSamp};
    let called = match &name.names[..] {
        [called] => called,
        [prefix, called] if prefix.name.eq_ignore_case(functions::SAFE_PREFIX) => called,
        _ => return Ok(()),
    };
    if !distinct
        || !matches!(
            BuiltinFunction::lookup(&[&called.name]),
            Some(Corr | CovarPop | CovarSamp)
        )
    {
        return Ok(());
    }
    Err(invalid!(
        span,
        "DISTINCT is not allowed for function {}",
        name.names[0].name.to_upper()
    ))
}

impl Analyzer<'_> {
    pub(super) fn resolve_call_arguments<'a>(
        &'a mut self,
        function: BuiltinFunction,
        call: &'a UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<functions::Call<'a>> {
        let special = function.special_argument();
        let mut args = Vec::with_capacity(call.args.len() + 1);
        let mut spans = Vec::new();
        for (index, arg) in call.args.iter().enumerate() {
            match special.filter(|(position, _)| *position == index) {
                Some((_, SpecialArgument::DatePart)) => args.push(date_part_argument(arg)?),
                Some((_, SpecialArgument::Interval)) => {
                    self.resolve_interval_argument(arg, scope, &mut args)?;
                }
                Some((_, SpecialArgument::NormalizeMode)) => {
                    args.push(normalize_mode_argument(arg)?);
                }
                None => args.push(self.resolve_expr(argument_value(arg), scope)?),
            }
            if special.is_some() {
                spans.resize(args.len(), Some(argument_value(arg).span()));
            }
        }
        let arg_spans = match special {
            Some(_) => ArgumentSpans::Each(spans),
            None => ArgumentSpans::Source(call.args),
        };
        Ok(functions::Call {
            arg_spans,
            ..functions::Call::written(function, call, args, self.fold_env())
        })
    }

    fn resolve_interval_argument(
        &mut self,
        arg: &ast::Expr,
        scope: &Scope,
        out: &mut Vec<r::Expr>,
    ) -> Result<()> {
        let ast::Expr::IntervalExpr {
            value,
            part,
            part_to,
            span,
        } = arg.unparenthesized()
        else {
            return Err(Error::type_mismatch(
                arg.span(),
                "Expected INTERVAL expression",
            ));
        };
        let resolved_value = self.resolve_expr(value, scope)?;
        let date_part = super::extract::resolve_date_part_identifier(part)?;
        if let Some(to) = part_to {
            super::extract::resolve_date_part_identifier(to)?;
            return Err(Error::type_mismatch(
                *span,
                "INTERVAL argument only support single date part field.",
            ));
        }
        out.push(self.coerce_interval_value(resolved_value, value.span())?);
        out.push(super::extract::date_part_literal(date_part));
        Ok(())
    }

    fn coerce_interval_value(&self, value: r::Expr, at: Span) -> Result<r::Expr> {
        let is_text = *value.ty() == Type::String
            && matches!(value, r::Expr::Literal { .. } | r::Expr::Parameter { .. });
        if !is_text && !implicitly_coerces_to(&value, &Type::Int64) {
            return Err(Error::type_mismatch(
                at,
                "Interval value must be coercible to INT64 type",
            ));
        }
        add_cast_or_convert_literal(value, &Type::Int64, self.fold_env(), Some(at))
    }
}

fn date_part_argument(arg: &ast::Expr) -> Result<r::Expr> {
    let part = super::extract::resolve_date_part_argument(arg)?;
    Ok(super::extract::date_part_literal(part))
}

fn normalize_mode_argument(arg: &ast::Expr) -> Result<r::Expr> {
    let ast::Expr::Path(path) = arg.unparenthesized() else {
        reject!(arg.span(), "Argument is not a valid NORMALIZE mode");
    };
    if path.names.len() != 1 {
        reject!(
            arg.span(),
            "Argument is not a valid NORMALIZE mode: {}",
            path.to_sql()
        );
    }
    let name = &path.names[0].name;
    let mut modes = NORMALIZE_MODE.values.iter();
    let Some((_, mode)) = modes.find(|(mode, _)| mode.eq_ignore_case(name)) else {
        reject!(arg.span(), "Argument is not a valid NORMALIZE mode: {name}");
    };
    Ok(r::Expr::literal(
        r::Value::Enum(*mode),
        Type::Enum(&NORMALIZE_MODE),
    ))
}
