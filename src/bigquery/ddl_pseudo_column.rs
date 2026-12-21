use crate::Column;
use crate::ascii::EqIgnoreCase as _;
use crate::types::Type;

/// A pseudo-column of an ingestion-time partitioned table, which DDL such as
/// `PARTITION BY` can refer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DdlPseudoColumn {
    /// `_PARTITIONDATE`, of type `DATE`.
    PartitionDate,
    /// `_PARTITIONTIME`, of type `TIMESTAMP`.
    PartitionTime,
}

impl DdlPseudoColumn {
    /// Every pseudo-column.
    pub const ALL: [DdlPseudoColumn; 2] = [
        DdlPseudoColumn::PartitionDate,
        DdlPseudoColumn::PartitionTime,
    ];

    /// The upper-case name, such as `_PARTITIONTIME`.
    pub const fn name(self) -> &'static str {
        match self {
            DdlPseudoColumn::PartitionDate => "_PARTITIONDATE",
            DdlPseudoColumn::PartitionTime => "_PARTITIONTIME",
        }
    }

    /// The pseudo-column's type.
    pub fn ty(self) -> Type {
        match self {
            DdlPseudoColumn::PartitionDate => Type::Date,
            DdlPseudoColumn::PartitionTime => Type::Timestamp,
        }
    }

    /// The pseudo-column called `name`, ignoring case.
    pub fn named(name: &str) -> Option<DdlPseudoColumn> {
        DdlPseudoColumn::ALL
            .into_iter()
            .find(|column| name.eq_ignore_case(column.name()))
    }
}

pub(crate) fn write_is_rejected_after_resolution(column: &Column) -> bool {
    let partition_date = DdlPseudoColumn::PartitionDate;
    column.is_pseudo_column()
        && !column.is_writable_column()
        && column.name().eq_ignore_case(partition_date.name())
        && *column.ty() == partition_date.ty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_matched_however_it_is_cased() {
        for (text, column) in [
            ("_PARTITIONDATE", DdlPseudoColumn::PartitionDate),
            ("_partitiondate", DdlPseudoColumn::PartitionDate),
            ("_PaRtItIoNtImE", DdlPseudoColumn::PartitionTime),
        ] {
            assert_eq!(DdlPseudoColumn::named(text), Some(column), "{text}");
        }
        for text in ["_PARTITION", "_partitiondates", "x", ""] {
            assert_eq!(DdlPseudoColumn::named(text), None, "{text}");
        }
        assert_eq!(DdlPseudoColumn::PartitionDate.ty(), Type::Date);
        assert_eq!(DdlPseudoColumn::PartitionTime.ty(), Type::Timestamp);
    }
}
