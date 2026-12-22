use std::cmp::Ordering;

use crate::analyzer::types;
use crate::analyzer::value::{FoldEnv, UnfoldableCast, unfoldable_cast_over_literal};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

/// What a signature requires of an argument besides its type.
#[derive(Clone, Copy)]
pub(super) struct ArgConstraint {
    form: ArgForm,
    is_non_null: bool,
    min: Option<i64>,
    max: Option<i64>,
}

#[derive(Clone, Copy)]
pub(super) enum ArgForm {
    Any,
    /// Any expression whose type supports it.
    Of(Comparability),
    ConstantExpression,
    AnalysisTimeConstant,
    LiteralOrParameter,
    LiteralParameterOrCatalogConstant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Comparability {
    Ordering,
    Grouping,
}

impl Comparability {
    fn word(self) -> &'static str {
        match self {
            Comparability::Ordering => "ordering",
            Comparability::Grouping => "grouping",
        }
    }

    fn holds(self, ty: &Type) -> bool {
        match self {
            Comparability::Ordering => types::supports_ordering(ty),
            Comparability::Grouping => types::supports_grouping(ty),
        }
    }
}

fn bad_arg_prefix(arg: BadArgument<'_>, arity: usize, sql_name: &str) -> String {
    match arg {
        BadArgument::Named(name) => format!("Argument '{name}' to {sql_name}"),
        BadArgument::At(_) if arity == 1 => format!("The argument to {sql_name}"),
        BadArgument::At(index) => format!("Argument {} to {sql_name}", index + 1),
    }
}

#[derive(Clone, Copy)]
pub(super) enum BadArgument<'a> {
    At(usize),
    Named(&'a str),
}

impl ArgConstraint {
    pub(super) const fn new(form: ArgForm) -> Self {
        ArgConstraint {
            form,
            is_non_null: false,
            min: None,
            max: None,
        }
    }

    pub(super) const fn non_null(mut self) -> Self {
        self.is_non_null = true;
        self
    }

    pub(super) const fn at_least(mut self, min: i64) -> Self {
        self.min = Some(min);
        self
    }

    pub(super) const fn at_most(mut self, max: i64) -> Self {
        self.max = Some(max);
        self
    }

    pub(super) fn check_argument(
        self,
        arg: &r::Expr,
        bad: BadArgument<'_>,
        arity: usize,
        sql_name: &dyn Fn() -> String,
        at: Span,
    ) -> Result<()> {
        let value = remove_wrapping_casts(arg);
        let is_literal = matches!(value, r::Expr::Literal { .. });
        let is_literal_or_parameter = is_literal
            || matches!(
                value,
                r::Expr::Parameter { .. }
                    | r::Expr::ArgumentRef {
                        argument_kind: r::ArgumentKind::NotAggregate,
                        ..
                    }
            );
        let (holds, requirement) = match self.form {
            ArgForm::Any => return Ok(()),
            ArgForm::Of(comparability) => (comparability.holds(arg.ty()), comparability.word()),
            ArgForm::ConstantExpression => (
                crate::analyzer::is_constant_expression(arg),
                "a constant expression",
            ),
            ArgForm::AnalysisTimeConstant => (is_literal, "an analysis time constant"),
            ArgForm::LiteralOrParameter => {
                (is_literal_or_parameter, "a literal or query parameter")
            }
            ArgForm::LiteralParameterOrCatalogConstant => (
                is_literal_or_parameter || matches!(value, r::Expr::Constant { .. }),
                "a literal or query parameter",
            ),
        };
        if holds {
            return Ok(());
        }
        let argument = bad_arg_prefix(bad, arity, &sql_name());
        Err(match self.form {
            ArgForm::Of(_) => Error::type_mismatch(
                Some(at),
                format!(
                    "{argument} must support {requirement}; Type {} does not",
                    arg.ty().short_type_name()
                ),
            ),
            _ => Error::invalid_clause_argument(
                Some(at),
                format!("{argument} must be {requirement}"),
            ),
        })
    }

    pub(super) fn check_value(
        self,
        arg: &r::Expr,
        bad: BadArgument<'_>,
        arity: usize,
        sql_name: &dyn Fn() -> String,
        at: Span,
        env: FoldEnv<'_>,
    ) -> Result<()> {
        let prefix = || bad_arg_prefix(bad, arity, &sql_name());
        let reject = |what: &str| {
            Err(Error::invalid_clause_argument(
                Some(at),
                format!("{} must be {what}", prefix()),
            ))
        };
        let r::Expr::Literal { value, .. } = arg else {
            if let Some(UnfoldableCast { null_possible }) = unfoldable_cast_over_literal(arg, env)?
                && (self.min.is_some() || self.max.is_some() || (self.is_non_null && null_possible))
            {
                return Err(Error::unsupported(format!(
                    "{} is a CAST bigquerysql cannot constant-fold, so its value cannot be \
                     checked against the constraint GoogleSQL applies to the folded literal",
                    prefix()
                )));
            }
            return Ok(());
        };
        if matches!(value, r::Value::Null) {
            return if self.is_non_null {
                reject("non-NULL")
            } else {
                Ok(())
            };
        }
        let satisfies = |bound: i64, predicate: fn(Ordering) -> bool| match value {
            r::Value::Int64(v) => predicate(v.cmp(&bound)),
            r::Value::Float64(v) => v.partial_cmp(&(bound as f64)).is_some_and(predicate),
            r::Value::Decimal(text) => {
                predicate(crate::encoding::decimal::compare_to_integer(text, bound))
            }
            _ => true,
        };
        let at_least = |b: i64| satisfies(b, Ordering::is_ge);
        let at_most = |b: i64| satisfies(b, Ordering::is_le);
        match (self.min, self.max) {
            (Some(min), Some(max)) if !(at_least(min) && at_most(max)) => {
                reject(&format!("between {min} and {max}"))
            }
            (Some(min), None) if !at_least(min) => reject(&format!("at least {min}")),
            (None, Some(max)) if !at_most(max) => reject(&format!("at most {max}")),
            _ => Ok(()),
        }
    }
}

pub(in crate::analyzer) fn remove_wrapping_casts(mut expr: &r::Expr) -> &r::Expr {
    while let r::Expr::Cast { expr: inner, .. } = expr {
        expr = inner;
    }
    expr
}
