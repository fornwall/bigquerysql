use super::node::node;
use super::{
    ClusterBy, CreateScope, Identifier, OptionsList, PartitionBy, PathExpression, Query,
    SqlSecurity,
};

node! {
    /// `CREATE [MATERIALIZED | APPROX] [RECURSIVE] VIEW name ... AS query`; a materialized
    /// replica, `AS REPLICA OF source`, sets `replica_source` instead of `query`.
    CreateViewStatement {
        -kind: ViewKind, name: PathExpression, columns: Option<ColumnWithOptionsList>,
        partition_by: Option<PartitionBy>, cluster_by: Option<ClusterBy>,
        options: Option<OptionsList>, query: Option<Query>,
        replica_source: Option<PathExpression>, +scope: CreateScope, +is_or_replace: bool,
        +is_if_not_exists: bool, +sql_security: SqlSecurity, +recursive: bool,
    } as kind.node_name(),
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
