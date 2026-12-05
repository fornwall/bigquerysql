use super::create::labelled;
use super::dump::{Dump, Dumper, node};
use super::{
    ClusterBy, Collate, Expr, OptionsList, PartitionBy, PathExpression, TableElementList,
    WithConnectionClause, WithPartitionColumnsClause,
};
use crate::labelled_enum::labelled_enum;

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum LoadInsertionMode {
        Into => "into",
        Overwrite => "overwrite",
    }
    fn label(self) -> &'static str;
}

node!(AuxLoadDataStatement label: |n| {
    let mut mods = vec![n.insertion_mode.label()];
    if n.is_temp_table {
        mods.push("is_temp");
    }
    labelled("AuxLoadDataStatement", &mods)
}, {
    -insertion_mode: LoadInsertionMode, -is_temp_table: bool, !name: PathExpression,
    ?elements: TableElementList, ?partitions: AuxLoadDataPartitionsClause, ?collate: Collate,
    ?partition_by: PartitionBy, ?cluster_by: ClusterBy, ?options: OptionsList,
    !from_files: AuxLoadDataFromFilesOptionsList,
    ?with_partition_columns: WithPartitionColumnsClause, ?with_connection: WithConnectionClause,
});

node!(AuxLoadDataPartitionsClause label: |n| if n.is_overwrite {
    "AuxLoadDataPartitionsClause(is_overwrite)"
} else {
    "AuxLoadDataPartitionsClause"
}, {
    -is_overwrite: bool, !filter: Expr,
});

node!(AuxLoadDataFromFilesOptionsList { !options: OptionsList });
