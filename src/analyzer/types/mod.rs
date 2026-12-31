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
    coerces_by_value, coerces_implicitly, coercion_cost, expected_type_found, implicitly_coerces_to,
};
pub(super) use conversion::{
    add_cast_or_convert_literal, add_cast_or_convert_literal_with_collation,
};
pub(super) use literal::{
    collapse_explicit_literal_struct, is_error_call, is_untyped, is_untyped_argument,
    is_untyped_empty_array, is_untyped_null_argument, is_untyped_parameter, retype_error_call,
};
pub(crate) use literal::{is_literal, is_string_literal, is_untyped_null, literal_value};
pub(crate) use properties::supports_grouping;
pub(super) use properties::{
    range_element, range_of, reject_unorderable_order_by, supports_equality, supports_ordering,
    ungroupable_description, unpartitionable_description,
};
pub(super) use supertype::{
    Arg, Operand, Untyped, ValueSource, common_supertype, no_supertype_of_measures,
    set_operation_column_supertype, unify_args,
};
pub(super) use type_syntax::{
    array_of, resolve_cast_type, resolve_constructor_array_type, resolve_constructor_struct_type,
    resolve_constructor_type, resolve_signature_type, resolve_type_path,
};
pub(crate) use type_syntax::{resolve_standalone_type, resolve_variable_type};

use super::*;
use crate::column_schema::RoundingMode;
use crate::types::EnumType;

pub(crate) static DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY: EnumType = EnumType {
    name: "DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY",
    values: &[("LAPLACE_THRESHOLD", 1), ("PUBLIC_GROUPS", 2)],
};

pub(crate) static DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY: EnumType =
    EnumType {
        name: "DIFFERENTIAL_PRIVACY_COUNT_DISTINCT_CONTRIBUTION_BOUNDING_STRATEGY",
        values: &[("AUTO", 1), ("SAMPLING", 2), ("GREEDY", 3), ("MATCHING", 4)],
    };

pub(crate) static BITWISE_AGG_MODE: EnumType = EnumType {
    name: "BITWISE_AGG_MODE",
    values: &[("STRICT", 1), ("PAD", 2)],
};

pub(crate) static ROUNDING_MODE: EnumType = EnumType {
    name: "ROUNDING_MODE",
    values: &[
        (RoundingMode::HalfAwayFromZero.as_str(), 1),
        (RoundingMode::HalfEven.as_str(), 2),
    ],
};

pub(crate) static NORMALIZE_MODE: EnumType = EnumType {
    name: "NORMALIZE_MODE",
    values: &[("NFC", 0), ("NFKC", 1), ("NFD", 2), ("NFKD", 3)],
};
