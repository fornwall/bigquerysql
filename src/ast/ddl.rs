use super::node::node;
use super::{
    ClusterBy, Collate, CreateScope, ForVersionClause, IndexType, OptionsList, PartitionBy,
    PathExpression, Query, TableElementList, WhereClause, WithConnectionClause,
};
use crate::labelled_enum::labelled_enum;

labelled_enum! {
    /// The kind of object a `DROP` statement, or `ALTER` or `CREATE SNAPSHOT`, names.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
    pub enum SchemaObjectKind {
        Table => "TABLE",
        SnapshotTable => "SNAPSHOT TABLE",
        View => "VIEW",
        Schema => "SCHEMA",
        ExternalTable => "EXTERNAL TABLE",
        ExternalSchema => "EXTERNAL SCHEMA",
        Index => "INDEX",
        SearchIndex => "SEARCH INDEX",
        VectorIndex => "VECTOR INDEX",
        AiIndex => "AI INDEX",
        Constant => "CONSTANT",
        Database => "DATABASE",
        Model => "MODEL",
        Connection => "CONNECTION",
        Sequence => "SEQUENCE",
        Procedure => "PROCEDURE",
        Function => "FUNCTION",
        TableFunction => "TABLE FUNCTION",
        AggregateFunction => "AGGREGATE FUNCTION",
        ApproxView => "APPROX VIEW",
        MaterializedView => "MATERIALIZED VIEW",
        LiveTable => "LIVE TABLE",
        PropertyGraph => "PROPERTY GRAPH",
        PropertyGraphType => "PROPERTY GRAPH TYPE",
    }
    pub fn name(self) -> &'static str;
}

impl SchemaObjectKind {
    pub(crate) fn index_type(self) -> Option<IndexType> {
        match self {
            SchemaObjectKind::SearchIndex => Some(IndexType::Search),
            SchemaObjectKind::VectorIndex => Some(IndexType::Vector),
            SchemaObjectKind::AiIndex => Some(IndexType::Ai),
            _ => None,
        }
    }
}

node! {
    /// `CREATE [TEMP] TABLE name [(elements)] [LIKE | CLONE | COPY source] ... [AS query]`.
    CreateTableStatement {
        name: PathExpression, elements: Option<TableElementList>,
        like_path: Option<PathExpression>, clone_from: Option<CloneDataSource>,
        copy_from: Option<CopyDataSource>, collate: Option<Collate>,
        partition_by: Option<PartitionBy>, cluster_by: Option<ClusterBy>,
        with_connection: Option<WithConnectionClause>, options: Option<OptionsList>,
        query: Option<Query>, +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE SNAPSHOT TABLE name CLONE source [OPTIONS (...)]`.
    CreateSnapshotTableStatement {
        name: PathExpression, clone_from: CloneDataSource, options: Option<OptionsList>,
        +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE SNAPSHOT SCHEMA name CLONE source [OPTIONS (...)]`.
    CreateSnapshotStatement {
        name: PathExpression, clone_from: CloneDataSource, options: Option<OptionsList>,
        +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE LIVE TABLE name ... [AS query]`.
    CreateLiveTableStatement {
        name: PathExpression, elements: Option<TableElementList>, collate: Option<Collate>,
        partition_by: Option<PartitionBy>, cluster_by: Option<ClusterBy>,
        with_connection: Option<WithConnectionClause>, options: Option<OptionsList>,
        query: Option<Query>, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE [TEMP] EXTERNAL TABLE name [(elements)] ... OPTIONS (...)`.
    CreateExternalTableStatement {
        name: PathExpression, elements: Option<TableElementList>,
        like_path: Option<PathExpression>, collate: Option<Collate>,
        with_partition_columns: Option<WithPartitionColumnsClause>,
        with_connection: Option<WithConnectionClause>, options: OptionsList, +scope: CreateScope,
        +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `WITH PARTITION COLUMNS [(column type, ...)]` of an external table.
    WithPartitionColumnsClause { elements: Option<TableElementList> },
    /// `CLONE source [FOR SYSTEM_TIME AS OF ...] [WHERE ...]`, or one source of `CLONE DATA`.
    CloneDataSource {
        path: PathExpression, for_system_time: Option<ForVersionClause>,
        where_clause: Option<WhereClause>,
    },
    /// The `UNION ALL`-separated sources of `CLONE DATA`.
    list CloneDataSourceList { CloneDataSource },
    /// `CLONE DATA INTO target FROM source [UNION ALL source ...]`.
    CloneDataStatement { target: PathExpression, sources: CloneDataSourceList },
    /// `COPY source [FOR SYSTEM_TIME AS OF ...] [WHERE ...]` of `CREATE TABLE`.
    CopyDataSource {
        path: PathExpression, for_system_time: Option<ForVersionClause>,
        where_clause: Option<WhereClause>,
    },
}
