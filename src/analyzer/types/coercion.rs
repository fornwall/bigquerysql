use super::conversion::{add_cast_or_convert_literal, coerce_null};
use super::literal::{is_untyped_argument, is_untyped_empty_array};
use super::supertype::{Arg, Fields, Operand, ValueSource, supertypes};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::{Type, TypeComparisons, TypePairs};

pub(in crate::analyzer) fn coerces_implicitly(from: &Type, to: &Type) -> bool {
    from.equals(to)
        || match (from, to) {
            (Type::GraphElement(from), Type::GraphElement(to)) => from.coerces_to(to),
            (Type::GraphPath(from), Type::GraphPath(to)) => {
                from.node_type().coerces_to(to.node_type())
                    && from.edge_type().coerces_to(to.edge_type())
            }
            _ => supertypes(from).contains(to),
        }
}

pub(in crate::analyzer) fn coercion_cost(a: &Type, b: &Type) -> u32 {
    kind_cost(a).abs_diff(kind_cost(b))
}

pub(super) fn kind_cost(ty: &Type) -> i32 {
    match ty {
        Type::DatePart | Type::NormalizeMode | Type::Enum(_) => 1,
        Type::Time => 2,
        Type::Datetime => 3,
        Type::Timestamp => 8,
        Type::Date => 9,
        Type::Bool => 10,
        Type::Int64 => 14,
        Type::Numeric => 15,
        Type::BigNumeric => 16,
        Type::Float64 => 17,
        Type::String => 19,
        Type::Struct(_) => 22,
        Type::Array(_) => 23,
        Type::Geography => 24,
        Type::Json => 26,
        Type::Interval => 27,
        Type::Range(_) => 29,
        Type::GraphElement(_) => 30,
        Type::GraphPath(_) => 33,
        Type::Measure(_) => 34,
        Type::Bytes => 38,
    }
}

pub(in crate::analyzer) fn expected_type_found(target: &str, actual: &str) -> String {
    format!("Expected type {target}; found {actual}")
}

impl crate::analyzer::Analyzer<'_> {
    pub(in crate::analyzer) fn coerce_to_bool(
        &self,
        expr: r::Expr,
        clause: &str,
        at: Span,
    ) -> Result<r::Expr> {
        let expr = coerce_null(expr, &Type::Bool, self.fold_env());
        if *expr.ty() != Type::Bool {
            return Err(Error::type_mismatch(
                Some(at),
                format!(
                    "{clause} should return type BOOL, but returns {}",
                    crate::analyzer::functions::argument_user_facing_name(&expr)
                ),
            ));
        }
        Ok(expr)
    }

    pub(in crate::analyzer) fn coerce_expr_to_type(
        &self,
        expr: r::Expr,
        target: &Type,
        at: Option<Span>,
        kind: AnalysisKind,
        make_error: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::Expr> {
        if !implicitly_coerces_to(&expr, target) {
            return Err(Error::analysis_of(
                kind,
                at,
                make_error(
                    &target.short_type_name(),
                    &crate::analyzer::functions::argument_user_facing_name(&expr),
                ),
            ));
        }
        add_cast_or_convert_literal(expr, target, self.fold_env(), at)
    }
}

pub(in crate::analyzer) fn implicitly_coerces_to(e: &r::Expr, target: &Type) -> bool {
    if is_untyped_argument(e) || is_untyped_empty_array(e) {
        return true;
    }
    operand_implicitly_coerces_to(
        Operand::of(e),
        target,
        &mut TypePairs::default(),
        &mut TypeComparisons::default(),
    )
}

fn operand_implicitly_coerces_to<'a>(
    operand: Operand<'a>,
    target: &'a Type,
    seen: &mut TypePairs,
    comparisons: &mut TypeComparisons<'a>,
) -> bool {
    let from = operand.ty;
    if operand.source == ValueSource::Expression
        && matches!(operand.fields, Fields::FromType)
        && !seen.first_visit(from, target)
    {
        return true;
    }
    if comparisons.equals(from, target) {
        return true;
    }
    if coerces_by_value(operand, target) {
        return true;
    }
    if from.is_composite() || target.is_composite() {
        return composite_coerces_to(operand, target, seen, comparisons);
    }
    coerces_implicitly(from, target)
}

fn composite_coerces_to<'a>(
    from: Operand<'a>,
    to: &'a Type,
    seen: &mut TypePairs,
    comparisons: &mut TypeComparisons<'a>,
) -> bool {
    match (from.ty, to) {
        (Type::Array(_) | Type::Struct(_), _) if comparisons.equivalent(from.ty, to) => true,
        (Type::Array(_), Type::Array(_)) => false,
        (Type::Struct(a), Type::Struct(b)) if a.len() == b.len() => {
            b.iter()
                .enumerate()
                .all(|(index, target)| match from.field(index) {
                    Arg::Untyped(_) => true,
                    Arg::Typed(field) => {
                        operand_implicitly_coerces_to(field, &target.ty, seen, comparisons)
                    }
                })
        }
        _ => false,
    }
}

/// Whether a value of type `from` can be assigned to a variable, column or parameter
/// of type `to`: the types are equal, or `from` coerces implicitly to `to`.
pub fn type_is_assignable(from: &Type, to: &Type) -> bool {
    operand_implicitly_coerces_to(
        Operand::plain(from),
        to,
        &mut TypePairs::default(),
        &mut TypeComparisons::default(),
    )
}

/// Whether `operand` coerces to `to` because its value is written into the query rather than
/// computed: a literal or a query parameter takes the literal-only coercions, and an untyped
/// FLOAT64 literal also becomes a NUMERIC or BIGNUMERIC.
pub(in crate::analyzer) fn coerces_by_value(operand: Operand<'_>, to: &Type) -> bool {
    let from = operand.ty;
    (operand.source != ValueSource::Expression && is_literal_only_coercion(from, to))
        || operand.is_literal()
            && *from == Type::Float64
            && matches!(to, Type::Numeric | Type::BigNumeric)
}

pub(super) fn is_literal_only_coercion(from: &Type, to: &Type) -> bool {
    *from == Type::String
        && matches!(
            to,
            Type::Date | Type::Timestamp | Type::Time | Type::Datetime | Type::Enum(_)
        )
}
