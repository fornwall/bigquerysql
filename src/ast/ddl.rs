use super::node::node;
use super::{
    ClusterBy, Collate, CreateScope, ForVersionClause, IndexType, OptionsList, PartitionBy,
    PathExpression, Query, TableElementList, WhereClause, WithConnectionClause,
};
use crate::labelled_enum::labelled_enum;

labelled_enum! {
    /// The kind of object a `DROP` statement, or `ALTER` or `CREATE SNAPSHOT`, names.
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
        like_path: Option<PathExpression>, clone_from: Option<TableDataSource>,
        copy_from: Option<TableDataSource>, collate: Option<Collate>,
        partition_by: Option<PartitionBy>, cluster_by: Option<ClusterBy>,
        with_connection: Option<WithConnectionClause>, options: Option<OptionsList>,
        query: Option<Query>, +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE SNAPSHOT TABLE name CLONE source [OPTIONS (...)]`.
    CreateSnapshotTableStatement {
        name: PathExpression, clone_from: TableDataSource, options: Option<OptionsList>,
        +is_or_replace: bool, +is_if_not_exists: bool,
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
    /// `CLONE source` or `COPY source`, with `[FOR SYSTEM_TIME AS OF ...] [WHERE ...]`.
    TableDataSource {
        /// Whether the source follows `COPY`.
        -is_copy: bool,
        path: PathExpression, for_system_time: Option<ForVersionClause>,
        where_clause: Option<WhereClause>,
    } as if *is_copy { "CopyDataSource" } else { "CloneDataSource" },
}

impl TableDataSource {
    pub(crate) fn keyword(&self) -> &'static str {
        if self.is_copy { "COPY" } else { "CLONE" }
    }
}

impl CreateTableStatement {
    /// The table that `CLONE`, or else `COPY`, names.
    pub(crate) fn clone_or_copy_source(&self) -> Option<&TableDataSource> {
        self.clone_from.as_ref().or(self.copy_from.as_ref())
    }
}
