use super::node::node;
use super::{
    ForVersionClause, FunctionParameters, Identifier, OptionsList, PathExpression, Privileges,
    SchemaObjectKind,
};
use crate::labelled_enum::labelled_enum;

node! {
    /// `DROP object_kind [IF EXISTS] name [RESTRICT | CASCADE]` for the object kinds without
    /// their own drop node.
    DropStatement {
        -object_kind: SchemaObjectKind, +is_if_exists: bool, +drop_mode: DropMode,
        name: PathExpression,
    } as format!("DropStatement {}", object_kind.name()),
}

labelled_enum! {
    /// The `RESTRICT` or `CASCADE` suffix of a [`DropStatement`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum DropMode {
        /// Neither suffix.
        Unspecified => None,
        /// `RESTRICT`
        Restrict => Some("drop_mode=RESTRICT"),
        /// `CASCADE`
        Cascade => Some("drop_mode=CASCADE"),
    }
    pub(super) fn label(self) -> Option<&'static str>;
}

impl DropMode {
    /// The suffix keyword, empty for [`DropMode::Unspecified`].
    pub fn sql(self) -> &'static str {
        match self {
            DropMode::Unspecified => "",
            DropMode::Restrict => "RESTRICT",
            DropMode::Cascade => "CASCADE",
        }
    }
}

node! {
    /// `DROP {FUNCTION | TABLE FUNCTION | SNAPSHOT TABLE | MATERIALIZED VIEW | ... INDEX}
    /// [IF EXISTS] name ...`; `parameters` holds a function's written signature and `target`
    /// the table after an index's `ON`.
    DropObjectStatement {
        -kind: SchemaObjectKind, name: PathExpression, parameters: Option<FunctionParameters>,
        target: Option<PathExpression>, +is_if_exists: bool,
    } as kind
        .drop_object_node_name()
        .expect("DropObjectStatement holds a kind that drops to its own node"),
}

impl SchemaObjectKind {
    pub(crate) fn drop_object_node_name(self) -> Option<&'static str> {
        match self {
            SchemaObjectKind::Function => Some("DropFunctionStatement"),
            SchemaObjectKind::TableFunction => Some("DropTableFunctionStatement"),
            SchemaObjectKind::SnapshotTable => Some("DropSnapshotTableStatement"),
            SchemaObjectKind::MaterializedView => Some("DropMaterializedViewStatement"),
            SchemaObjectKind::SearchIndex => Some("DropSearchIndexStatement"),
            SchemaObjectKind::VectorIndex => Some("DropVectorIndexStatement"),
            SchemaObjectKind::AiIndex => Some("DropAiIndexStatement"),
            _ => None,
        }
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
    /// `DROP PRIVILEGE RESTRICTION [IF EXISTS] ON privileges ON object_type name`.
    DropPrivilegeRestrictionStatement {
        privileges: Privileges, object_type: Identifier, name: PathExpression,
        -is_if_exists: bool,
    },
}
