use crate::error::{Error, Result, Span};
use crate::types::Type;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct TypeProperties {
    ordering: bool,
    equality: bool,
    grouping_key: bool,
}

fn type_properties(ty: &Type) -> TypeProperties {
    let (ordering, equality, grouping_key) = match ty {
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
        | Type::Uuid => (true, true, true),
        Type::GraphElement(_) => (false, true, true),
        Type::GraphPath(_) => (false, true, false),
        Type::Array(_)
        | Type::Struct(_)
        | Type::Json
        | Type::Geography
        | Type::Proto(_)
        | Type::Measure(_) => (false, false, false),
    };
    TypeProperties {
        ordering,
        equality,
        grouping_key,
    }
}

pub(in crate::analyzer) fn supports_ordering(ty: &Type) -> bool {
    type_properties(ty).ordering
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
    ty.find_composite_leaf(false, |ty| !type_properties(ty).equality)
        .is_none()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyUse {
    Grouping,
    Partitioning,
}

pub(super) fn no_key_type(ty: &Type, use_: KeyUse) -> Option<&Type> {
    ty.find_composite_leaf(true, |ty| {
        (use_ == KeyUse::Partitioning && matches!(ty, Type::Float32 | Type::Float64))
            || !type_properties(ty).grouping_key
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
    let rejected = range_element(&element).is_none();
    let range = Type::Range(Arc::new(element));
    if rejected {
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
