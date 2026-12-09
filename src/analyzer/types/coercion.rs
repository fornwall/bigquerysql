use super::cast::explicit_cast_allowed;
use super::conversion::{
    add_cast_or_convert_literal, coerce_null, unsupported_float32_literal_coercion,
};
use super::literal::{is_untyped_argument, is_untyped_empty_array};
use super::supertype::{Arg, Fields, Operand, supertypes};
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

pub(in crate::analyzer) fn array_coerces_implicitly(from: &Type, to: &Type) -> bool {
    debug_assert!(
        matches!(from, Type::Array(_)) && matches!(to, Type::Array(_)),
        "array coercion compares two arrays: {from} to {to}"
    );
    from.equivalent(to)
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
        Type::Uint32 => 11,
        Type::Int32 => 12,
        Type::Uint64 => 13,
        Type::Int64 => 14,
        Type::Numeric => 15,
        Type::BigNumeric => 16,
        Type::Float64 => 17,
        Type::Float32 => 18,
        Type::String => 19,
        Type::Proto(_) => 21,
        Type::Struct(_) => 22,
        Type::Array(_) => 23,
        Type::Geography => 24,
        Type::Json => 26,
        Type::Interval => 27,
        Type::Range(_) => 29,
        Type::GraphElement(_) => 30,
        Type::Uuid => 32,
        Type::GraphPath(_) => 33,
        Type::Measure(_) => 34,
        Type::Bytes => 38,
    }
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) enum CoercionMode {
    ImplicitAssignment,
    ExplicitCoercion,
    ImplicitCoercion,
}

impl CoercionMode {
    fn admits(self, e: &r::Expr, target: &Type) -> Result<bool> {
        match self {
            CoercionMode::ImplicitAssignment => Ok(
                implicitly_coerces_to(e, target)? || is_assignment_only_coercion(e.ty(), target)
            ),
            CoercionMode::ImplicitCoercion => implicitly_coerces_to(e, target),
            CoercionMode::ExplicitCoercion => {
                if is_untyped_argument(e) || is_untyped_empty_array(e) {
                    return Ok(true);
                }
                Ok(explicit_cast_allowed(e.ty(), target))
            }
        }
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
        mode: CoercionMode,
        at: Option<Span>,
        kind: AnalysisKind,
        make_error: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::Expr> {
        if !mode.admits(&expr, target)? {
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

pub(in crate::analyzer) fn implicitly_coerces_to(e: &r::Expr, target: &Type) -> Result<bool> {
    if is_untyped_argument(e) || is_untyped_empty_array(e) {
        return Ok(true);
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
) -> Result<bool> {
    let from = operand.ty;
    if !operand.literal
        && !operand.parameter
        && matches!(operand.fields, Fields::FromType)
        && !seen.first_visit(from, target)
    {
        return Ok(true);
    }
    #[cfg(test)]
    crate::types::sharing_tests::record_visit();
    if comparisons.equals(from, target) {
        return Ok(true);
    }
    if operand.literal && *target == Type::Float32 && is_float_literal_coercion(from, target) {
        return Err(unsupported_float32_literal_coercion());
    }
    if coerces_by_value(operand, target) {
        return Ok(true);
    }
    if from.is_composite() || target.is_composite() {
        return composite_coerces_to(operand, target, seen, comparisons);
    }
    Ok(coerces_implicitly(from, target))
}

fn composite_coerces_to<'a>(
    from: Operand<'a>,
    to: &'a Type,
    seen: &mut TypePairs,
    comparisons: &mut TypeComparisons<'a>,
) -> Result<bool> {
    match (from.ty, to) {
        (Type::Array(_) | Type::Struct(_), _) if comparisons.equivalent(from.ty, to) => Ok(true),
        (Type::Array(_), Type::Array(_)) => Ok(false),
        (Type::Struct(a), Type::Struct(b)) if a.len() == b.len() => {
            for (index, target) in b.iter().enumerate() {
                let coerces = match from.field(index) {
                    Arg::UntypedNull | Arg::UntypedEmptyArray => true,
                    Arg::Typed(field) => {
                        operand_implicitly_coerces_to(field, &target.ty, seen, comparisons)?
                    }
                };
                if !coerces {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Whether a value of type `from` can be assigned to a variable, column or parameter
/// of type `to`: the types are equal, `from` coerces implicitly to `to`, or the
/// coercion is one only assignment allows, such as `INT64` into `INT32`.
pub fn type_is_assignable(from: &Type, to: &Type) -> bool {
    let mut comparisons = TypeComparisons::default();
    if comparisons.equals(from, to) {
        return true;
    }
    if from.is_composite() || to.is_composite() {
        return composite_coerces_to(
            Operand::plain(from),
            to,
            &mut TypePairs::default(),
            &mut comparisons,
        )
        .expect("only a FLOAT32 literal coercion rejects, and a plain operand is no literal");
    }
    coerces_implicitly(from, to) || is_assignment_only_coercion(from, to)
}

fn is_assignment_only_coercion(from: &Type, to: &Type) -> bool {
    matches!(
        (from, to),
        (Type::Int64, Type::Int32) | (Type::Uint64, Type::Uint32)
    )
}

pub(in crate::analyzer) enum AssignmentCoercion {
    Equal,
    Coercible,
    Incompatible,
}

pub(in crate::analyzer) fn assignment_coercion(
    from: &Type,
    to: &Type,
    produces_untyped_literal: bool,
) -> AssignmentCoercion {
    if from.equals(to) {
        return AssignmentCoercion::Equal;
    }
    if type_is_assignable(from, to) || produces_untyped_literal {
        AssignmentCoercion::Coercible
    } else {
        AssignmentCoercion::Incompatible
    }
}

/// Whether `operand` coerces to `to` because its value is written into the query rather than
/// computed: a literal or a query parameter takes the literal-only coercions, and an untyped
/// literal also takes the narrowing ones, such as INT64 to INT32 or FLOAT64 to NUMERIC.
pub(in crate::analyzer) fn coerces_by_value(operand: Operand<'_>, to: &Type) -> bool {
    let from = operand.ty;
    ((operand.literal || operand.parameter) && is_literal_only_coercion(from, to))
        || (operand.literal
            && (is_float_literal_coercion(from, to) || is_narrowing_literal_coercion(from, to)))
}

pub(super) fn is_literal_only_coercion(from: &Type, to: &Type) -> bool {
    (*from == Type::String
        && matches!(
            to,
            Type::Date | Type::Timestamp | Type::Time | Type::Datetime | Type::Uuid | Type::Enum(_)
        ))
        || (matches!(from, Type::Int32 | Type::Int64) && integer_coerces_to(to))
}

fn integer_coerces_to(to: &Type) -> bool {
    match to {
        Type::Enum(enum_type) => !enum_type.is_opaque(),
        _ => false,
    }
}

pub(super) fn is_float_literal_coercion(from: &Type, to: &Type) -> bool {
    *from == Type::Float64 && matches!(to, Type::Float32 | Type::Numeric | Type::BigNumeric)
}

fn is_narrowing_literal_coercion(from: &Type, to: &Type) -> bool {
    use Type::{Float32, Int32, Int64, Uint32, Uint64};
    (matches!(from, Int32 | Int64 | Uint32 | Uint64) && integer_coerces_to(to))
        || matches!(
            (from, to),
            (Int32, Uint32 | Uint64 | Float32)
                | (Int64, Int32 | Uint32 | Uint64 | Float32)
                | (Uint32, Int32 | Float32)
                | (Uint64, Int32 | Int64 | Uint32 | Float32)
        )
}
