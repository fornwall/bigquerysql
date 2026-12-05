use super::alter::if_exists_label;
use super::create::labelled;
use super::dump::{Dump, Dumper, node};
use super::{
    ForVersionClause, FunctionParameters, Identifier, OptionsList, PathExpression, Privileges,
    SchemaObjectKind,
};
use crate::labelled_enum::labelled_enum;

node!(DropStatement label: |n| {
    let mut mods: Vec<&str> = Vec::new();
    if n.is_if_exists {
        mods.push("is_if_exists");
    }
    if let Some(mode) = n.drop_mode.label() {
        mods.push(mode);
    }
    labelled(&format!("DropStatement {}", n.object_kind.name()), &mods)
}, {
    -object_kind: SchemaObjectKind, -is_if_exists: bool, -drop_mode: DropMode,
    !name: PathExpression,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum DropMode {
        Unspecified => None,
        Restrict => Some("drop_mode=RESTRICT"),
        Cascade => Some("drop_mode=CASCADE"),
    }
    fn label(self) -> Option<&'static str>;
}

impl DropMode {
    pub fn sql(self) -> &'static str {
        match self {
            DropMode::Unspecified => "",
            DropMode::Restrict => "RESTRICT",
            DropMode::Cascade => "CASCADE",
        }
    }
}

node!(DropObjectStatement label: |n| {
    let node = n
        .kind
        .drop_object_node_name()
        .expect("DropObjectStatement holds a kind that drops to its own node");
    if_exists_label(node, n.is_if_exists)
}, {
    -kind: SchemaObjectKind, !name: PathExpression, ?parameters: FunctionParameters,
    ?target: PathExpression, -is_if_exists: bool,
});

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
            SchemaObjectKind::Table
            | SchemaObjectKind::View
            | SchemaObjectKind::Schema
            | SchemaObjectKind::ExternalTable
            | SchemaObjectKind::ExternalSchema
            | SchemaObjectKind::Index
            | SchemaObjectKind::Constant
            | SchemaObjectKind::Database
            | SchemaObjectKind::Model
            | SchemaObjectKind::Connection
            | SchemaObjectKind::Sequence
            | SchemaObjectKind::Procedure
            | SchemaObjectKind::AggregateFunction
            | SchemaObjectKind::ApproxView
            | SchemaObjectKind::LiveTable
            | SchemaObjectKind::PropertyGraph
            | SchemaObjectKind::PropertyGraphType => None,
        }
    }
}

node!(UndropStatement {
    !name: PathExpression, -is_if_not_exists: bool, ?for_system_time: ForVersionClause,
    ?options: OptionsList,
});

node!(DropRowAccessPolicyStatement
    label: |n| if_exists_label("DropRowAccessPolicyStatement", n.is_if_exists),
    { !name: PathExpression, !target: PathExpression, -is_if_exists: bool }
);

node! {
    DropAllRowAccessPoliciesStatement { !target: PathExpression, -has_access_keyword: bool },
    DropPrivilegeRestrictionStatement {
        !privileges: Privileges, !object_type: Identifier, !name: PathExpression,
        -is_if_exists: bool,
    },
}
