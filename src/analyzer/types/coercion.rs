use super::conversion::{add_cast_or_convert_literal, coerce_null};
use super::supertype::{Arg, Fields, Operand, ValueSource, supertypes};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Type, VisitedStructs};

pub(crate) fn coerces_implicitly(from: &Type, to: &Type) -> bool {
    from.equals(to)
        || match (from, to) {
            (Type::GraphElement(from), Type::GraphElement(to)) => from.coerces_to(to),
            (Type::GraphPath(from), Type::GraphPath(to)) => {
                from.node_type.coerces_to(&to.node_type) && from.edge_type.coerces_to(&to.edge_type)
            }
            _ => supertypes(from).contains(to),
        }
}

pub(crate) fn coercion_cost(a: &Type, b: &Type) -> u32 {
    kind_cost(a).abs_diff(kind_cost(b))
}

pub(super) fn kind_cost(ty: &Type) -> i32 {
    match ty {
        Type::DatePart | Type::Enum(_) => 1,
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

pub(crate) fn expected_type_found(target: &str, actual: &str) -> String {
    format!("Expected type {target}; found {actual}")
}

impl crate::analyzer::Analyzer<'_> {
    pub(crate) fn coerce_to_bool(&self, expr: r::Expr, clause: &str, at: Span) -> Result<r::Expr> {
        let expr = coerce_null(expr, &Type::Bool, self.fold_env());
        if *expr.ty() != Type::Bool {
            return Err(Error::type_mismatch(
                at,
                format!(
                    "{clause} should return type BOOL, but returns {}",
                    crate::analyzer::functions::argument_user_facing_name(&expr)
                ),
            ));
        }
        Ok(expr)
    }

    pub(crate) fn coerce_expr_to_type(
        &self,
        expr: r::Expr,
        target: &Type,
        at: Option<Span>,
        make_error: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::Expr> {
        if !implicitly_coerces_to(&expr, target) {
            return Err(Error::type_mismatch(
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

pub(crate) fn implicitly_coerces_to(e: &r::Expr, target: &Type) -> bool {
    argument_coerces_to(Arg::of(e), target, &mut VisitedStructs::default())
}

/// Whether a value of type `from` can be assigned to a variable, column or parameter
/// of type `to`: the types are equal, or `from` coerces implicitly to `to`.
pub fn type_is_assignable(from: &Type, to: &Type) -> bool {
    let from = Arg::Typed(Operand::plain(from));
    argument_coerces_to(from, to, &mut VisitedStructs::default())
}

fn argument_coerces_to(arg: Arg<'_>, to: &Type, visited: &mut VisitedStructs) -> bool {
    let Arg::Typed(operand) = arg else {
        return true;
    };
    match (operand.ty, to) {
        (Type::Struct(from), Type::Struct(to)) => {
            let decided_by_type = matches!(operand.fields, Fields::FromType);
            let mut fields = to.iter().enumerate();
            from.len() == to.len()
                && (decided_by_type && !visited.insert(from, to)
                    || fields.all(|(index, to)| {
                        argument_coerces_to(operand.field(index), &to.ty, visited)
                    }))
        }
        (Type::Array(_), Type::Array(_)) => operand.ty.equivalent(to),
        _ => coerces_implicitly(operand.ty, to) || coerces_by_value(operand, to),
    }
}

/// Whether `operand` coerces to `to` because its value is written into the query rather than
/// computed: a literal or a query parameter takes the literal-only coercions, and an untyped
/// FLOAT64 literal also becomes a NUMERIC or BIGNUMERIC.
pub(crate) fn coerces_by_value(operand: Operand<'_>, to: &Type) -> bool {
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
