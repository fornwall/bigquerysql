use super::node::node;
use super::{ForVersionClause, FunctionParameters, OptionsList, PathExpression, SchemaObjectKind};
use crate::labelled_enum::labelled_enum;

node! {
    /// `DROP object_kind [IF EXISTS] name ... [RESTRICT | CASCADE]`; `parameters` holds a
    /// function's written signature and `target` the table after an index's `ON`.
    DropStatement {
        -object_kind: SchemaObjectKind, +is_if_exists: bool, +drop_mode: DropMode,
        name: PathExpression, parameters: Option<FunctionParameters>,
        target: Option<PathExpression>,
    } as object_kind.drop_node_name(),
}

labelled_enum! {
    /// The `RESTRICT` or `CASCADE` suffix of a [`DropStatement`].
    pub enum DropMode {
        /// Neither suffix.
        Unspecified => None,
        /// `RESTRICT`
        Restrict => Some("RESTRICT"),
        /// `CASCADE`
        Cascade => Some("CASCADE"),
    }
    pub fn label(self) -> Option<&'static str>;
}

impl SchemaObjectKind {
    fn drop_node_name(self) -> String {
        let own_node = match self {
            SchemaObjectKind::Function => "DropFunctionStatement",
            SchemaObjectKind::TableFunction => "DropTableFunctionStatement",
            SchemaObjectKind::SnapshotTable => "DropSnapshotTableStatement",
            SchemaObjectKind::MaterializedView => "DropMaterializedViewStatement",
            SchemaObjectKind::SearchIndex => "DropSearchIndexStatement",
            SchemaObjectKind::VectorIndex => "DropVectorIndexStatement",
            SchemaObjectKind::AiIndex => "DropAiIndexStatement",
            _ => return format!("DropStatement {}", self.name()),
        };
        own_node.to_owned()
    }
}

node! {
    /// `UNDROP SCHEMA [IF NOT EXISTS] name [FOR SYSTEM_TIME AS OF ...] [OPTIONS (...)]`.
    UndropStatement {
        name: PathExpression, -is_if_not_exists: bool, for_system_time: Option<ForVersionClause>,
        options: Option<OptionsList>,
    },
    /// `DROP ROW ACCESS POLICY [IF EXISTS] name ON target`.
    DropRowAccessPolicyStatement {
        name: PathExpression, target: PathExpression, +is_if_exists: bool,
    },
    /// `DROP ALL ROW [ACCESS] POLICIES ON target`.
    DropAllRowAccessPoliciesStatement { target: PathExpression, -has_access_keyword: bool },
}
