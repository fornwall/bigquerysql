use crate::error::Error;
use crate::types::{Type, TypeComparisons, TypePairs};

pub(in crate::analyzer) fn cast_allowed(from: &Type, to: &Type) -> bool {
    use Type::*;
    if from.is_numeric() && to.is_numeric() {
        return true;
    }
    let textual = |ty: &Type| {
        matches!(
            ty,
            Bool | Bytes
                | Date
                | Timestamp
                | Time
                | Datetime
                | Interval
                | Range(_)
                | Uuid
                | Int32
                | Int64
                | Uint32
                | Uint64
                | Float32
                | Float64
                | Numeric
                | BigNumeric
        )
    };
    if (*from == String && textual(to)) || (textual(from) && *to == String) {
        return true;
    }
    if let (Range(from_element), Range(to_element)) = (from, to) {
        return from_element.equals(to_element);
    }
    if matches!(to, Enum(_)) && matches!(from, String | Int32 | Int64 | Uint32 | Uint64) {
        return true;
    }
    matches!(
        (from, to),
        (Bool, Int32 | Int64 | Uint32 | Uint64)
            | (Int32 | Int64 | Uint32 | Uint64, Bool)
            | (Bytes, Uuid)
            | (Uuid, Bytes)
            | (Date, Datetime | Timestamp)
            | (Timestamp, Date | Datetime | Time)
            | (Datetime, Date | Time | Timestamp)
    )
}

pub(in crate::analyzer) fn explicit_cast_allowed(from: &Type, to: &Type) -> bool {
    explicit_cast_allowed_impl(
        from,
        to,
        &mut TypePairs::default(),
        &mut TypeComparisons::default(),
    )
}

fn explicit_cast_allowed_impl<'a>(
    from: &'a Type,
    to: &'a Type,
    seen: &mut TypePairs,
    comparisons: &mut TypeComparisons<'a>,
) -> bool {
    if !seen.first_visit(from, to) {
        return true;
    }
    #[cfg(test)]
    crate::types::sharing_tests::record_visit();
    match (from, to) {
        (Type::Struct(a), Type::Struct(b)) => {
            a.len() == b.len()
                && a.iter().zip(b.iter()).all(|(p, q)| {
                    comparisons.exact(&p.ty, &q.ty)
                        || explicit_cast_allowed_impl(&p.ty, &q.ty, seen, comparisons)
                })
        }
        (Type::Array(_), _) => comparisons.equivalent(from, to),
        (Type::Struct(_), _) | (_, Type::Struct(_) | Type::Array(_)) => false,
        _ => cast_allowed(from, to),
    }
}

pub(in crate::analyzer) fn cast_resolution_error(
    span: crate::Span,
    from: &Type,
    to: &Type,
) -> Error {
    let prefix = if matches!(from, Type::Array(_)) && matches!(to, Type::Array(_)) {
        "Casting between arrays with incompatible element types is not supported: "
    } else {
        ""
    };
    Error::invalid_cast(
        Some(span),
        format!(
            "{prefix}Invalid cast from {} to {}",
            from.short_type_name(),
            to.short_type_name()
        ),
    )
}
