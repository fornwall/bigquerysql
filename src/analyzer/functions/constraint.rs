use std::cmp::Ordering;

use crate::analyzer::types;
use crate::analyzer::value::{Declined, FoldEnv, declined_fold_over_literal};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

#[derive(Clone, Copy)]
pub(super) struct ArgConstraint {
    pub(super) must_support: Option<Comparability>,
    pub(super) must_be_constant_expression: bool,
    pub(super) analysis_time_constant: bool,
    pub(super) not_aggregate: bool,
    pub(super) allow_catalog_constant: bool,
    pub(super) non_null: bool,
    pub(super) min: Option<i64>,
    pub(super) max: Option<i64>,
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
    pub(super) const NONE: ArgConstraint = ArgConstraint {
        must_support: None,
        must_be_constant_expression: false,
        analysis_time_constant: false,
        not_aggregate: false,
        allow_catalog_constant: false,
        non_null: false,
        min: None,
        max: None,
    };

    pub(super) fn check_argument(
        self,
        arg: &r::Expr,
        bad: BadArgument<'_>,
        arity: usize,
        sql_name: &dyn Fn() -> String,
        at: Span,
    ) -> Result<()> {
        let must = |requirement: &str| {
            format!(
                "{} must {requirement}",
                bad_arg_prefix(bad, arity, &sql_name())
            )
        };
        if let Some(must_support) = self.must_support
            && !must_support.holds(arg.ty())
        {
            return Err(Error::type_mismatch(
                Some(at),
                must(&format!(
                    "support {}; Type {} does not",
                    must_support.word(),
                    arg.ty().short_type_name()
                )),
            ));
        }
        if self.must_be_constant_expression && !crate::analyzer::is_constant_expression(arg) {
            return Err(Error::invalid_clause_argument(
                Some(at),
                must("be a constant expression"),
            ));
        }
        if self.analysis_time_constant
            && !matches!(remove_wrapping_casts(arg), r::Expr::Literal { .. })
        {
            return Err(Error::invalid_clause_argument(
                Some(at),
                must("be an analysis time constant"),
            ));
        }
        if self.not_aggregate
            && !(self.allow_catalog_constant
                && matches!(remove_wrapping_casts(arg), r::Expr::Constant { .. }))
            && !matches!(
                remove_wrapping_casts(arg),
                r::Expr::Literal { .. }
                    | r::Expr::Parameter { .. }
                    | r::Expr::ArgumentRef {
                        argument_kind: r::ArgumentKind::NotAggregate,
                        ..
                    }
            )
        {
            return Err(Error::invalid_clause_argument(
                Some(at),
                must("be a literal or query parameter"),
            ));
        }
        Ok(())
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
            if let Declined::Fold { null_possible } = declined_fold_over_literal(arg, env)?
                && (self.min.is_some() || self.max.is_some() || (self.non_null && null_possible))
            {
                return Err(Error::unsupported(format!(
                    "{} is a CAST this emulator cannot constant-fold, so its value cannot be \
                     checked against the constraint upstream would have applied to the folded \
                     literal",
                    prefix()
                )));
            }
            return Ok(());
        };
        if matches!(value, r::Value::Null) {
            return if self.non_null {
                reject("non-NULL")
            } else {
                Ok(())
            };
        }
        let satisfies = |bound: i64, predicate: fn(Ordering) -> bool| match value {
            r::Value::Int64(v) => predicate(v.cmp(&bound)),
            r::Value::Float64(v) => v.partial_cmp(&(bound as f64)).is_some_and(predicate),
            r::Value::Decimal(image) => predicate(
                crate::encoding::decimal::compare_image_to_integer(image, bound),
            ),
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
