#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::create::labelled;
use super::dump::{Dump, Dumper, node};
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
    fn label(self) -> &'static str;
}

node!(
    /// `LOAD DATA {INTO | OVERWRITE} [TEMP TABLE] name ... FROM FILES (...)`.
    AuxLoadDataStatement label: |n| {
        let mut mods = vec![n.insertion_mode.label()];
        if n.is_temp_table {
            mods.push("is_temp");
        }
        labelled("AuxLoadDataStatement", &mods)
    }, {
        -insertion_mode: LoadInsertionMode, -is_temp_table: bool, !name: PathExpression,
        ?elements: TableElementList, ?partitions: AuxLoadDataPartitionsClause,
        ?collate: Collate, ?partition_by: PartitionBy, ?cluster_by: ClusterBy,
        ?options: OptionsList, !from_files: AuxLoadDataFromFilesOptionsList,
        ?with_partition_columns: WithPartitionColumnsClause,
        ?with_connection: WithConnectionClause,
    }
);

node!(
    /// `[OVERWRITE] PARTITIONS (filter)` of `LOAD DATA`.
    AuxLoadDataPartitionsClause label: |n| if n.is_overwrite {
        "AuxLoadDataPartitionsClause(is_overwrite)"
    } else {
        "AuxLoadDataPartitionsClause"
    }, {
        -is_overwrite: bool, !filter: Expr,
    }
);

node!(
    /// `FROM FILES (options)` of `LOAD DATA`.
    AuxLoadDataFromFilesOptionsList { !options: OptionsList }
);
