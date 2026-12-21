use crate::error::{Error, Result, Span};
use crate::types::Type;
use std::sync::Arc;

/// What the values of a type can be used for, each use including the ones before it.
#[derive(PartialEq, PartialOrd)]
enum Comparison {
    Unsupported,
    Equality,
    Grouping,
    Ordering,
}

/// How values of `ty` compare, leaving aside the types it contains.
fn comparison(ty: &Type) -> Comparison {
    match ty {
        Type::Int32
        | Type::Int64
        | Type::Uint32
        | Type::Uint64
        | Type::Bool
        | Type::Float32
        | Type::Float64
        | Type::String
        | Type::Bytes
        | Type::Date
        | Type::DatePart
        | Type::NormalizeMode
        | Type::Enum(_)
        | Type::Timestamp
        | Type::Time
        | Type::Datetime
        | Type::Numeric
        | Type::BigNumeric
        | Type::Interval
        | Type::Range(_)
        | Type::Uuid => Comparison::Ordering,
        Type::GraphElement(_) => Comparison::Grouping,
        Type::GraphPath(_) => Comparison::Equality,
        Type::Array(_)
        | Type::Struct(_)
        | Type::Json
        | Type::Geography
        | Type::Proto(_)
        | Type::Measure(_) => Comparison::Unsupported,
    }
}

pub(in crate::analyzer) fn supports_ordering(ty: &Type) -> bool {
    comparison(ty) == Comparison::Ordering
}

pub(in crate::analyzer) fn reject_unorderable_order_by(ty: &Type, at: Span) -> Result<()> {
    if supports_ordering(ty) {
        return Ok(());
    }
    Err(Error::type_mismatch(
        Some(at),
        format!(
            "ORDER BY does not support expressions of type {}",
            ty.short_type_name()
        ),
    ))
}

pub(in crate::analyzer) fn supports_equality(ty: &Type) -> bool {
    ty.find_leaf(false, |ty| comparison(ty) < Comparison::Equality)
        .is_none()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyUse {
    Grouping,
    Partitioning,
}

pub(super) fn no_key_type(ty: &Type, use_: KeyUse) -> Option<&Type> {
    ty.find_leaf(true, |ty| {
        (use_ == KeyUse::Partitioning && matches!(ty, Type::Float32 | Type::Float64))
            || comparison(ty) < Comparison::Grouping
    })
}

pub(in crate::analyzer) fn supports_grouping(ty: &Type) -> bool {
    no_key_type(ty, KeyUse::Grouping).is_none()
}

fn unusable_key_description(ty: &Type, use_: KeyUse) -> Option<String> {
    let culprit = no_key_type(ty, use_)?;
    Some(if std::ptr::eq(culprit, ty) {
        ty.external_name().to_string()
    } else {
        format!(
            "{} containing {}",
            ty.external_name(),
            culprit.external_name()
        )
    })
}

pub(in crate::analyzer) fn ungroupable_description(ty: &Type) -> Option<String> {
    unusable_key_description(ty, KeyUse::Grouping)
}

pub(in crate::analyzer) fn unpartitionable_description(ty: &Type) -> Option<String> {
    unusable_key_description(ty, KeyUse::Partitioning)
}

pub(in crate::analyzer) fn range_element(
    ty: &Type,
) -> Option<crate::encoding::range::RangeElement> {
    use crate::encoding::range::RangeElement;
    match ty {
        Type::Date => Some(RangeElement::Date),
        Type::Datetime => Some(RangeElement::Datetime),
        Type::Timestamp => Some(RangeElement::Timestamp),
        _ => None,
    }
}

pub(in crate::analyzer) fn range_of(element: Type, at: Span) -> Result<Type> {
    let supported = range_element(&element).is_some();
    let range = Type::Range(Arc::new(element));
    if !supported {
        return Err(Error::feature_not_enabled(
            Some(at),
            format!(
                "Unsupported type: {} is not supported",
                range.short_type_name()
            ),
        ));
    }
    Ok(range)
}
