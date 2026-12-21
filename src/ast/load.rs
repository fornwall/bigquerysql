use super::node::node;
use super::{
    ClusterBy, Collate, Expr, OptionsList, PartitionBy, PathExpression, TableElementList,
    WithConnectionClause, WithPartitionColumnsClause,
};
use crate::labelled_enum::labelled_enum;

labelled_enum! {
    /// Whether `LOAD DATA` appends to or replaces the target table.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum LoadInsertionMode {
        /// `LOAD DATA INTO`
        Into => "into",
        /// `LOAD DATA OVERWRITE`
        Overwrite => "overwrite",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `LOAD DATA {INTO | OVERWRITE} [TEMP TABLE] name ... FROM FILES (...)`.
    AuxLoadDataStatement {
        +insertion_mode: LoadInsertionMode, +is_temp: bool, name: PathExpression,
        elements: Option<TableElementList>, partitions: Option<AuxLoadDataPartitionsClause>,
        collate: Option<Collate>, partition_by: Option<PartitionBy>,
        cluster_by: Option<ClusterBy>, options: Option<OptionsList>,
        from_files: AuxLoadDataFromFilesOptionsList,
        with_partition_columns: Option<WithPartitionColumnsClause>,
        with_connection: Option<WithConnectionClause>,
    },
    /// `[OVERWRITE] PARTITIONS (filter)` of `LOAD DATA`.
    AuxLoadDataPartitionsClause { +is_overwrite: bool, filter: Expr },
    /// `FROM FILES (options)` of `LOAD DATA`.
    AuxLoadDataFromFilesOptionsList { options: OptionsList },
}
