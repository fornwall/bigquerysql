use super::dump::{Dump, Dumper, node};
use super::{
    ClusterBy, CreateScope, Identifier, OptionsList, PartitionBy, PathExpression, Query,
    SqlSecurity,
};

node!(CreateViewStatement label: |n| {
    let mut mods = super::create::create_statement_modifiers(
        n.scope,
        n.is_or_replace,
        n.is_if_not_exists,
    );
    if let Some(security) = n.sql_security.label() {
        mods.push(security);
    }
    if n.recursive {
        mods.push("recursive");
    }
    super::create::labelled(n.kind.node_name(), &mods)
}, {
    -kind: ViewKind, !name: PathExpression, ?columns: ColumnWithOptionsList,
    ?partition_by: PartitionBy, ?cluster_by: ClusterBy, ?options: OptionsList, ?query: Query,
    ?replica_source: PathExpression, -scope: CreateScope, -is_or_replace: bool,
    -is_if_not_exists: bool, -recursive: bool, -sql_security: SqlSecurity,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    View,
    Materialized,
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

    pub fn keyword(self) -> &'static str {
        match self {
            ViewKind::View => "VIEW",
            ViewKind::Materialized => "MATERIALIZED VIEW",
            ViewKind::Approx => "APPROX VIEW",
        }
    }
}

node! {
    ColumnWithOptionsList { ..columns: ColumnWithOptions },
    ColumnWithOptions { !name: Identifier, ?options: OptionsList },
}
