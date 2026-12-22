use crate::analyzer::expr::CallArguments;
use crate::analyzer::expr::call::UnresolvedCall;
use crate::analyzer::functions::{self, ArgumentSpans, argument_value};
use crate::analyzer::{Analyzer, Scope};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::resolved as r;
use crate::types::Type;

/// An argument that is not an expression.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpecialArgument {
    DatePart,
    /// `INTERVAL value part`, which fills two parameters.
    Interval,
    NormalizeMode,
}

/// Whether `call`, of `function`, is `COUNT(*)`, which takes no DISTINCT.
pub(super) fn is_count_star(function: BuiltinFunction, call: &UnresolvedCall<'_>) -> Result<bool> {
    if function != BuiltinFunction::Count || call.args.len() != 1 || !call.args.starts_with_star() {
        return Ok(false);
    }
    if call.distinct {
        return Err(Error::invalid_clause(
            Some(call.span),
            "COUNT(*) cannot be used with DISTINCT",
        ));
    }
    Ok(true)
}

/// Makes a call of `COUNT(*)` one of its own function, and returns the function `call` is of.
pub(in crate::analyzer) fn rewrite_count_star(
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
pub(in crate::analyzer) fn reject_distinct_on_binary_stats(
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
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "DISTINCT is not allowed for function {}",
            name.names[0].name.to_upper()
        ),
    ))
}

impl Analyzer<'_> {
    pub(super) fn resolve_call_arguments<'a>(
        &'a mut self,
        function: BuiltinFunction,
        call: &'a UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<functions::Call<'a>> {
        let special = function.definition().special_argument;
        let mut args = Vec::with_capacity(call.args.len() + 1);
        let mut spans = Vec::new();
        for (index, arg) in call.args.iter().enumerate() {
            match special.filter(|(position, _)| usize::from(*position) == index) {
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
                Some(arg.span()),
                "Expected INTERVAL expression",
            ));
        };
        let resolved_value = self.resolve_expr(value, scope)?;
        let date_part = super::extract::resolve_date_part_identifier(part)?;
        if let Some(to) = part_to {
            super::extract::resolve_date_part_identifier(to)?;
            return Err(Error::type_mismatch(
                Some(*span),
                "INTERVAL argument only support single date part field.",
            ));
        }
        out.push(self.coerce_interval_value(resolved_value, value.span())?);
        out.push(super::extract::date_part_literal(date_part));
        Ok(())
    }

    fn coerce_interval_value(&self, value: r::Expr, at: crate::error::Span) -> Result<r::Expr> {
        use crate::analyzer::types;
        if *value.ty() == Type::Int64 {
            return Ok(value);
        }
        if *value.ty() == Type::String
            && matches!(value, r::Expr::Literal { .. } | r::Expr::Parameter { .. })
        {
            return match value {
                r::Expr::Literal {
                    value,
                    has_explicit_type,
                    ..
                } => {
                    let value = match value {
                        r::Value::Null => r::Value::Null,
                        r::Value::String(text) => {
                            r::Value::Int64(crate::encoding::int64::parse(&text).map_err(|_| {
                                types::cast_failure(
                                    Some(at),
                                    &crate::encoding::literal::to_string_literal(&text),
                                    &Type::Int64,
                                )
                            })?)
                        }
                        _ => unreachable!("a STRING literal contains text or NULL"),
                    };
                    Ok(r::Expr::Literal {
                        value,
                        ty: Type::Int64,
                        has_explicit_type,
                        float_literal_id: r::FloatLiteralId::default(),
                    })
                }
                parameter => Ok(r::Expr::cast(parameter, Type::Int64)),
            };
        }
        if types::implicitly_coerces_to(&value, &Type::Int64) {
            return types::add_cast_or_convert_literal(
                value,
                &Type::Int64,
                self.fold_env(),
                Some(at),
            );
        }
        Err(Error::type_mismatch(
            Some(at),
            "Interval value must be coercible to INT64 type",
        ))
    }
}

fn date_part_argument(arg: &ast::Expr) -> Result<r::Expr> {
    let part = super::extract::resolve_date_part_argument(arg)?;
    Ok(super::extract::date_part_literal(part))
}

fn normalize_mode_argument(arg: &ast::Expr) -> Result<r::Expr> {
    let ast::Expr::Path(path) = arg.unparenthesized() else {
        return Err(Error::invalid_clause_argument(
            Some(arg.span()),
            "Argument is not a valid NORMALIZE mode",
        ));
    };
    if path.names.len() != 1 {
        return Err(Error::invalid_clause_argument(
            Some(arg.span()),
            format!("Argument is not a valid NORMALIZE mode: {}", path.to_sql()),
        ));
    }
    let name = &path.names[0].name;
    let Some(mode) = crate::types::NormalizeMode::parse(name) else {
        return Err(Error::invalid_clause_argument(
            Some(arg.span()),
            format!("Argument is not a valid NORMALIZE mode: {name}"),
        ));
    };
    Ok(crate::analyzer::types::lit(
        r::Value::NormalizeMode(mode),
        Type::NormalizeMode,
    ))
}
