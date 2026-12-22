use crate::Column;
use crate::ascii::EqIgnoreCase as _;
use crate::types::Type;

/// A pseudo-column of an ingestion-time partitioned table, which DDL such as
/// `PARTITION BY` can refer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DdlPseudoColumn {
    PartitionDate,
    PartitionTime,
}

impl DdlPseudoColumn {
    pub(crate) const ALL: [DdlPseudoColumn; 2] = [
        DdlPseudoColumn::PartitionDate,
        DdlPseudoColumn::PartitionTime,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            DdlPseudoColumn::PartitionDate => "_PARTITIONDATE",
            DdlPseudoColumn::PartitionTime => "_PARTITIONTIME",
        }
    }

    pub(crate) fn ty(self) -> Type {
        match self {
            DdlPseudoColumn::PartitionDate => Type::Date,
            DdlPseudoColumn::PartitionTime => Type::Timestamp,
        }
    }
}

pub(crate) fn is_unwritable_partition_date(column: &Column) -> bool {
    let partition_date = DdlPseudoColumn::PartitionDate;
    column.is_pseudo_column()
        && !column.is_writable_column()
        && column.name().eq_ignore_case(partition_date.name())
        && *column.ty() == partition_date.ty()
}
