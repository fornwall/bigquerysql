use super::*;

node! {
    /// `CREATE [MATERIALIZED | APPROX] [RECURSIVE] VIEW name ... AS source`.
    CreateViewStatement {
        -kind: ViewKind, name: PathExpression, columns: Option<ColumnWithOptionsList>,
        partition_by: Option<PartitionBy>, cluster_by: Option<ClusterBy>,
        options: Option<OptionsList>, source: ViewSource, +scope: CreateScope,
        +is_or_replace: bool, +is_if_not_exists: bool, +sql_security: SqlSecurity,
        +recursive: bool,
    } as kind.node_name(),
    /// Where a view gets its rows.
    kind ViewSource {
        /// `query`
        Query(Query),
        /// `REPLICA OF view`, of a materialized view only.
        ReplicaOf(PathExpression),
    },
}

impl ViewSource {
    /// The query, unless the view is a replica.
    pub fn query(&self) -> Option<&Query> {
        match self {
            ViewSource::Query(query) => Some(query),
            ViewSource::ReplicaOf(_) => None,
        }
    }
}

/// Which kind of view a [`CreateViewStatement`] creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    /// `VIEW`
    View,
    /// `MATERIALIZED VIEW`
    Materialized,
    /// `APPROX VIEW`
    Approx,
}

impl ViewKind {
    fn node_name(self) -> &'static str {
        match self {
            ViewKind::View => "CreateViewStatement",
            ViewKind::Materialized => "CreateMaterializedViewStatement",
            ViewKind::Approx => "CreateApproxViewStatement",
        }
    }

    /// The keywords that name this kind of view, such as `"MATERIALIZED VIEW"`.
    pub fn keyword(self) -> &'static str {
        match self {
            ViewKind::View => "VIEW",
            ViewKind::Materialized => "MATERIALIZED VIEW",
            ViewKind::Approx => "APPROX VIEW",
        }
    }
}

node! {
    /// A view's `(column [OPTIONS (...)], ...)` list.
    list ColumnWithOptionsList { ColumnWithOptions },
    /// One column name of a view's column list, with its options.
    ColumnWithOptions { name: Identifier, options: Option<OptionsList> },
}
