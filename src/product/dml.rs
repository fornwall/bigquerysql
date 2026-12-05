use crate::{Column, Type};

pub(crate) fn write_is_rejected_after_resolution(column: &Column) -> bool {
    column.is_pseudo_column()
        && !column.is_writable_column()
        && column.name().eq_ignore_ascii_case("_PARTITIONDATE")
        && *column.ty() == Type::Date
}
