use crate::BuiltinFunction;
use crate::analyzer::expr::WrittenArguments;
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ascii;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::SpecialArgumentFamily as Family;
use crate::resolved as r;
use crate::types::Type;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Special {
    DatePart,
    Interval,
    NormalizeMode,
}

fn special_argument(family: Family, index: usize) -> Option<Special> {
    match (family, index) {
        (Family::DateAdd, 1) | (Family::GenerateChronoArray, 2) => Some(Special::Interval),
        (Family::DateDiff, 2) | (Family::DateTrunc, 1) => Some(Special::DatePart),
        (Family::StringNormalize, 1) => Some(Special::NormalizeMode),
        _ => None,
    }
}

pub(super) fn is_count_star(name: &str, args: WrittenArguments<'_>) -> bool {
    name.eq_ignore_ascii_case("count")
        && args.len() == 1
        && matches!(args.first(), Some(ast::Expr::Star { .. }))
}

pub(in crate::analyzer) fn count_star_rewrite<'a>(
    name: &'a str,
    args: WrittenArguments<'a>,
    distinct: bool,
    span: Span,
) -> Result<(Option<BuiltinFunction>, &'a str, WrittenArguments<'a>)> {
    if !is_count_star(name, args) {
        return Ok((None, name, args));
    }
    if distinct {
        return Err(Error::invalid_clause(
            Some(span),
            "COUNT(*) cannot be used with DISTINCT",
        ));
    }
    Ok((
        Some(BuiltinFunction::InternalCountStar),
        BuiltinFunction::InternalCountStar.name(),
        WrittenArguments::none(),
    ))
}

pub(in crate::analyzer) fn reject_distinct_on_binary_stats(
    name: &ast::PathExpression,
    distinct: bool,
    span: Span,
) -> Result<()> {
    if !distinct {
        return Ok(());
    }
    let applies = match &name.names[..] {
        [_] => true,
        [prefix, _] => prefix.name.eq_ignore_ascii_case(functions::SAFE_PREFIX),
        _ => false,
    };
    if !applies {
        return Ok(());
    }
    let last = &name.names[name.names.len() - 1].name;
    if !functions::refuses_distinct_by_name(ascii::lower(last).as_str()) {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(span),
        format!(
            "DISTINCT is not allowed for function {}",
            name.names[0].name.to_ascii_uppercase()
        ),
    ))
}

pub(in crate::analyzer) enum ArgumentSpans<'a> {
    AsWritten(WrittenArguments<'a>),
    Expanded(Vec<Span>),
    Slots(Vec<Option<Span>>),
}

impl ArgumentSpans<'_> {
    pub(in crate::analyzer) fn at(&self, index: usize) -> Option<Span> {
        match self {
            ArgumentSpans::AsWritten(args) => args.get(index).map(|arg| argument_value(arg).span()),
            ArgumentSpans::Expanded(spans) => spans.get(index).copied(),
            ArgumentSpans::Slots(spans) => spans.get(index).copied().flatten(),
        }
    }
}

impl From<Vec<Option<Span>>> for ArgumentSpans<'_> {
    fn from(slots: Vec<Option<Span>>) -> Self {
        ArgumentSpans::Slots(slots)
    }
}

fn any_named_argument(args: WrittenArguments<'_>) -> bool {
    args.iter()
        .any(|arg| matches!(arg, ast::Expr::NamedArgument { .. }))
}

pub(in crate::analyzer) fn written_names(
    args: WrittenArguments<'_>,
) -> Vec<Option<functions::WrittenName<'_>>> {
    args.iter()
        .map(|arg| match arg {
            ast::Expr::NamedArgument { name, .. } => Some(functions::WrittenName {
                name: name.name.as_str(),
                span: name.span,
            }),
            _ => None,
        })
        .collect()
}

pub(in crate::analyzer) fn argument_value(arg: &ast::Expr) -> &ast::Expr {
    match arg {
        ast::Expr::NamedArgument { value, .. } => value,
        _ => arg,
    }
}

pub(in crate::analyzer) fn bind_call_arguments(
    builtin: BuiltinFunction,
    args: WrittenArguments<'_>,
) -> Result<Option<functions::Binding<'_>>> {
    let written_by_name = any_named_argument(args);
    if !written_by_name && !functions::declares_argument_names(builtin) {
        return Ok(None);
    }
    let names = written_names(args);
    Ok(match functions::bind_named_arguments(builtin, &names)? {
        Some(binding) => Some(binding),
        None => written_by_name
            .then(|| functions::Binding::AsWritten(functions::NamedCall::as_written(&names))),
    })
}

impl Analyzer<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "the written call as the argument binder needs to see it: which builtin it \
                  resolved to, the alias the query spelled (which every message echoes), the \
                  special-argument family, the arguments, the call's span, the scope their \
                  values resolve in, and whether the first argument came from a chained call. \
                  Bundling them would name a shape nothing else has"
    )]
    pub(super) fn resolve_call_arguments<'a>(
        &mut self,
        builtin: BuiltinFunction,
        name: &str,
        family: Option<Family>,
        args: WrittenArguments<'a>,
        call_span: Span,
        scope: &Scope,
        input: functions::CallInput<'_>,
    ) -> Result<functions::BoundCall<'a, ArgumentSpans<'a>>> {
        let binding = bind_call_arguments(builtin, args);
        let mut out = Vec::with_capacity(args.len() + 1);
        let mut expanded = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            match family.and_then(|f| special_argument(f, index)) {
                Some(Special::DatePart) => out.push(date_part_argument(arg)?),
                Some(Special::Interval) => self.resolve_interval_argument(arg, scope, &mut out)?,
                Some(Special::NormalizeMode) => out.push(normalize_mode_argument(arg)?),
                None => out.push(self.resolve_expr(argument_value(arg), scope)?),
            }
            if family.is_some() {
                expanded.resize(out.len(), argument_value(arg).span());
            }
        }
        let spans = match family {
            Some(_) => ArgumentSpans::Expanded(expanded),
            None => ArgumentSpans::AsWritten(args),
        };
        functions::reject_measure_arguments(
            Some(builtin),
            &out,
            &|index| match &spans {
                ArgumentSpans::AsWritten(args) => args.get(index).map(ast::Expr::span),
                _ => spans.at(index),
            },
            call_span,
        )?;
        functions::BoundCall {
            args: out,
            spans,
            named: None,
        }
        .bind(binding?, builtin, name, args, call_span, input)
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
        } = arg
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
                        r::Value::String(image) => r::Value::Int64(
                            crate::encoding::int64::parse(&image).map_err(|_| {
                                types::cast_failure(
                                    Some(at),
                                    &crate::encoding::literal::to_string_literal(&image),
                                    &Type::Int64,
                                )
                            })?,
                        ),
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
        if types::implicitly_coerces_to(&value, &Type::Int64)? {
            return self.coerce_expr_to_type(
                value,
                &Type::Int64,
                types::CoercionMode::ExplicitCoercion,
                Some(at),
                AnalysisKind::TypeMismatch,
                &types::expected_type_found,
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
    let ast::Expr::Path(path) = arg else {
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
