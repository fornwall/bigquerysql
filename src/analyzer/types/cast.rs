use crate::error::Error;
use crate::types::{Type, VisitedStructs};

/// Whether `CAST` converts `from` to `to`, which may be the same type.
pub(crate) fn explicit_cast_allowed(from: &Type, to: &Type) -> bool {
    casts(from, to, &mut VisitedStructs::default())
}

fn casts(from: &Type, to: &Type, visited: &mut VisitedStructs) -> bool {
    match (from, to) {
        (Type::Struct(from), Type::Struct(to)) => {
            from.len() == to.len()
                && (!visited.insert(from, to)
                    || (from.iter().zip(&**to)).all(|(from, to)| casts(&from.ty, &to.ty, visited)))
        }
        (Type::Array(_), Type::Array(_)) => from.equivalent(to),
        _ => from.equals(to) || scalar_casts(from, to),
    }
}

fn scalar_casts(from: &Type, to: &Type) -> bool {
    use Type::*;
    let textual = |ty: &Type| {
        ty.is_numeric()
            || matches!(
                ty,
                Bool | Bytes | Date | Timestamp | Time | Datetime | Interval | Range(_)
            )
    };
    from.is_numeric() && to.is_numeric()
        || *from == String && textual(to)
        || textual(from) && *to == String
        || matches!(
            (from, to),
            (Bool, Int64)
                | (Int64, Bool)
                | (Date, Datetime | Timestamp)
                | (Timestamp, Date | Datetime | Time)
                | (Datetime, Date | Time | Timestamp)
        )
}

pub(crate) fn cast_resolution_error(span: crate::Span, from: &Type, to: &Type) -> Error {
    let prefix = if matches!(from, Type::Array(_)) && matches!(to, Type::Array(_)) {
        "Casting between arrays with incompatible element types is not supported: "
    } else {
        ""
    };
    invalid!(
        span,
        "{prefix}Invalid cast from {} to {}",
        from.short_type_name(),
        to.short_type_name()
    )
}
