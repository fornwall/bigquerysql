#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    ClusterBy, Collate, CreateScope, ForVersionClause, IndexType, OptionsList, PartitionBy,
    PathExpression, Query, TableElementList, WhereClause, WithConnectionClause,
};

/// The kind of object a `DROP` statement, or `ALTER` or `CREATE SNAPSHOT`, names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SchemaObjectKind {
    Table,
    SnapshotTable,
    View,
    Schema,
    ExternalTable,
    ExternalSchema,
    Index,
    SearchIndex,
    VectorIndex,
    AiIndex,
    Constant,
    Database,
    Model,
    Connection,
    Sequence,
    Procedure,
    Function,
    TableFunction,
    AggregateFunction,
    ApproxView,
    MaterializedView,
    LiveTable,
    PropertyGraph,
    PropertyGraphType,
}

impl SchemaObjectKind {
    /// The kind as written, such as `"MATERIALIZED VIEW"`.
    pub fn name(self) -> &'static str {
        match self {
            SchemaObjectKind::Table => "TABLE",
            SchemaObjectKind::SnapshotTable => "SNAPSHOT TABLE",
            SchemaObjectKind::View => "VIEW",
            SchemaObjectKind::Schema => "SCHEMA",
            SchemaObjectKind::ExternalTable => "EXTERNAL TABLE",
            SchemaObjectKind::ExternalSchema => "EXTERNAL SCHEMA",
            SchemaObjectKind::Index => "INDEX",
            SchemaObjectKind::SearchIndex => "SEARCH INDEX",
            SchemaObjectKind::VectorIndex => "VECTOR INDEX",
            SchemaObjectKind::AiIndex => "AI INDEX",
            SchemaObjectKind::Constant => "CONSTANT",
            SchemaObjectKind::Database => "DATABASE",
            SchemaObjectKind::Model => "MODEL",
            SchemaObjectKind::Connection => "CONNECTION",
            SchemaObjectKind::Sequence => "SEQUENCE",
            SchemaObjectKind::Procedure => "PROCEDURE",
            SchemaObjectKind::Function => "FUNCTION",
            SchemaObjectKind::TableFunction => "TABLE FUNCTION",
            SchemaObjectKind::AggregateFunction => "AGGREGATE FUNCTION",
            SchemaObjectKind::ApproxView => "APPROX VIEW",
            SchemaObjectKind::MaterializedView => "MATERIALIZED VIEW",
            SchemaObjectKind::LiveTable => "LIVE TABLE",
            SchemaObjectKind::PropertyGraph => "PROPERTY GRAPH",
            SchemaObjectKind::PropertyGraphType => "PROPERTY GRAPH TYPE",
        }
    }

    pub(crate) fn index_type(self) -> Option<IndexType> {
        match self {
            SchemaObjectKind::SearchIndex => Some(IndexType::Search),
            SchemaObjectKind::VectorIndex => Some(IndexType::Vector),
            SchemaObjectKind::AiIndex => Some(IndexType::Ai),
            SchemaObjectKind::Index
            | SchemaObjectKind::Table
            | SchemaObjectKind::SnapshotTable
            | SchemaObjectKind::View
            | SchemaObjectKind::Schema
            | SchemaObjectKind::ExternalTable
            | SchemaObjectKind::ExternalSchema
            | SchemaObjectKind::Constant
            | SchemaObjectKind::Database
            | SchemaObjectKind::Model
            | SchemaObjectKind::Connection
            | SchemaObjectKind::Sequence
            | SchemaObjectKind::Procedure
            | SchemaObjectKind::Function
            | SchemaObjectKind::TableFunction
            | SchemaObjectKind::AggregateFunction
            | SchemaObjectKind::ApproxView
            | SchemaObjectKind::MaterializedView
            | SchemaObjectKind::LiveTable
            | SchemaObjectKind::PropertyGraph
            | SchemaObjectKind::PropertyGraphType => None,
        }
    }
}

node!(
    /// `CREATE [TEMP] TABLE name [(elements)] [LIKE | CLONE | COPY source] ... [AS query]`.
    create CreateTableStatement {
        !name: PathExpression, ?elements: TableElementList, ?like_path: PathExpression,
        ?clone_from: CloneDataSource, ?copy_from: CopyDataSource, ?collate: Collate,
        ?partition_by: PartitionBy, ?cluster_by: ClusterBy,
        ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
        -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE SNAPSHOT TABLE name CLONE source [OPTIONS (...)]`.
    create(Default) CreateSnapshotTableStatement {
        !name: PathExpression, !clone_from: CloneDataSource, ?options: OptionsList,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE SNAPSHOT SCHEMA name CLONE source [OPTIONS (...)]`.
    create(Default) CreateSnapshotStatement {
        !name: PathExpression, !clone_from: CloneDataSource, ?options: OptionsList,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE LIVE TABLE name ... [AS query]`.
    create(Default) CreateLiveTableStatement {
        !name: PathExpression, ?elements: TableElementList, ?collate: Collate,
        ?partition_by: PartitionBy, ?cluster_by: ClusterBy,
        ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE [TEMP] EXTERNAL TABLE name [(elements)] ... OPTIONS (...)`.
    create CreateExternalTableStatement {
        !name: PathExpression, ?elements: TableElementList, ?like_path: PathExpression,
        ?collate: Collate, ?with_partition_columns: WithPartitionColumnsClause,
        ?with_connection: WithConnectionClause, !options: OptionsList, -scope: CreateScope,
        -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `WITH PARTITION COLUMNS [(column type, ...)]` of an external table.
    WithPartitionColumnsClause { ?elements: TableElementList }
);

node! {
    /// `CLONE source [FOR SYSTEM_TIME AS OF ...] [WHERE ...]`, or one source of `CLONE DATA`.
    CloneDataSource {
        !path: PathExpression, ?for_system_time: ForVersionClause, ?where_clause: WhereClause,
    },
    /// The `UNION ALL`-separated sources of `CLONE DATA`.
    CloneDataSourceList { ..sources: CloneDataSource },
    /// `CLONE DATA INTO target FROM source [UNION ALL source ...]`.
    CloneDataStatement { !target: PathExpression, !sources: CloneDataSourceList },
    /// `COPY source [FOR SYSTEM_TIME AS OF ...] [WHERE ...]` of `CREATE TABLE`.
    CopyDataSource {
        !path: PathExpression, ?for_system_time: ForVersionClause, ?where_clause: WhereClause,
    },
}
