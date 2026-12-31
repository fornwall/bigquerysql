use super::*;
use std::cmp::Ordering;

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
    /// An expression whose type supports this.
    Supporting(&'static str, fn(&Type) -> bool),
    ConstantExpression,
    AnalysisTimeConstant,
    /// A script variable is as good as a parameter.
    LiteralOrParameter,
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

    /// Checks what kind of expression `arg` is, which is at `at` and has `name` in errors.
    pub(super) fn check_form(
        self,
        arg: &r::Expr,
        name: &dyn Fn() -> String,
        at: Span,
    ) -> Result<()> {
        let value = remove_wrapping_casts(arg);
        let (holds, requirement) = match self.form {
            ArgForm::Any => return Ok(()),
            ArgForm::Supporting(word, is_supported) => (is_supported(arg.ty()), word),
            ArgForm::ConstantExpression => (is_constant_expression(arg), "a constant expression"),
            ArgForm::AnalysisTimeConstant => (
                matches!(value, r::Expr::Literal { .. }),
                "an analysis time constant",
            ),
            ArgForm::LiteralOrParameter => {
                let holds = match value {
                    r::Expr::Literal { .. }
                    | r::Expr::Parameter { .. }
                    | r::Expr::Constant { .. } => true,
                    r::Expr::ArgumentRef { argument_kind, .. } => {
                        *argument_kind == r::ArgumentKind::NotAggregate
                    }
                    _ => false,
                };
                (holds, "a literal or query parameter")
            }
        };
        if holds {
            return Ok(());
        }
        let (name, ty) = (name(), arg.ty());
        Err(match self.form {
            ArgForm::Supporting(..) => {
                mismatch!(
                    at,
                    "{name} must support {requirement}; Type {ty:#} does not"
                )
            }
            _ => invalid!(at, "{name} must be {requirement}"),
        })
    }

    /// The same for the value of `arg`, where analysis knows it.
    pub(super) fn check_value(
        self,
        arg: &r::Expr,
        name: &dyn Fn() -> String,
        at: Span,
    ) -> Result<()> {
        let reject = |what: &str| Err(invalid!(at, "{} must be {what}", name()));
        let value = match arg.as_literal() {
            Some(r::Value::Null) if self.is_non_null => return reject("non-NULL"),
            None | Some(r::Value::Null) => return Ok(()),
            Some(value) => value,
        };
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

pub(crate) fn remove_wrapping_casts(mut expr: &r::Expr) -> &r::Expr {
    while let r::Expr::Cast { expr: inner, .. } = expr {
        expr = inner;
    }
    expr
}
