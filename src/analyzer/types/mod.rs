mod cast;
mod coercion;
mod conversion;
mod literal;
mod properties;
mod supertype;
#[cfg(test)]
mod tests;
mod type_syntax;

pub(super) use cast::{cast_resolution_error, explicit_cast_allowed};
pub use coercion::type_is_assignable;
pub(super) use coercion::{
    CoercionMode, coerces_by_value, coerces_implicitly, coercion_cost, expected_type_found,
    implicitly_coerces_to,
};
pub(super) use conversion::{
    add_cast_or_convert_literal, add_cast_or_convert_literal_with_collation, cast_failure,
    coerce_null, folded_cast_value,
};
pub(super) use literal::{
    collapse_explicit_literal_struct, explicit_lit, float_lit, is_error_call, is_untyped_argument,
    is_untyped_empty_array, is_untyped_null, is_untyped_null_argument, is_untyped_parameter, lit,
    retype_error_call,
};
pub(crate) use literal::{is_literal, is_string_literal};
pub(super) use properties::{
    range_element, range_of, reject_unorderable_order_by, supports_equality, supports_grouping,
    supports_ordering, ungroupable_description, unpartitionable_description,
};
pub(super) use supertype::{
    Arg, Operand, Untyped, ValueSource, common_supertype, set_operation_column_supertype,
    unify_args,
};
pub(super) use type_syntax::{
    array_of, resolve_cast_type, resolve_constructor_array_type, resolve_constructor_struct_type,
    resolve_constructor_type, resolve_signature_type, resolve_type_path,
};
pub(crate) use type_syntax::{resolve_standalone_type, resolve_variable_type};

use crate::types::{EnumType, EnumValue, Type};
use std::sync::LazyLock;

macro_rules! opaque_enum_type {
    ($function:ident, $name:literal, [$($value:literal = $number:literal),+ $(,)?]) => {
        pub(crate) fn $function() -> Type {
            static TYPE: LazyLock<Type> = LazyLock::new(|| {
                Type::Enum(
                    EnumType::opaque($name, vec![$(EnumValue::new($value, $number)),+]).into(),
                )
            });
            LazyLock::force(&TYPE).clone()
        }
    };
}

opaque_enum_type!(
    differential_privacy_group_selection_strategy_type,
    "DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY",
    ["LAPLACE_THRESHOLD" = 1, "PUBLIC_GROUPS" = 2]
);

opaque_enum_type!(
    differential_privacy_count_distinct_strategy_type,
    "DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY",
    ["AUTO" = 1, "SAMPLING" = 2, "GREEDY" = 3, "MATCHING" = 4]
);

opaque_enum_type!(
    bitwise_agg_mode_type,
    "BITWISE_AGG_MODE",
    ["STRICT" = 1, "PAD" = 2]
);

pub(crate) fn rounding_mode_type() -> Type {
    static TYPE: LazyLock<Type> = LazyLock::new(|| {
        let values = crate::column_schema::RoundingMode::ALL
            .into_iter()
            .zip(1..)
            .map(|(mode, number)| EnumValue::new(mode.as_str(), number))
            .collect();
        Type::Enum(EnumType::opaque("ROUNDING_MODE", values).into())
    });
    LazyLock::force(&TYPE).clone()
}
