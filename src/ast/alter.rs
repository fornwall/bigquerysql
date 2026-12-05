use super::dump::{Dump, Dumper, affixed_labels, dump_delegating, node};
use super::{
    AddToRestricteeListClause, Collate, ColumnDefinition, ColumnSchema, Expr, FilterUsingClause,
    GeneratedColumnInfo, GrantToClause, Identifier, IndexType, OptionsList, PathExpression,
    RemoveFromRestricteeListClause, RestrictToClause, RevokeFromClause, TableConstraint,
};
use crate::error::Span;

node!(AlterStatement label: |n| if_exists_label(n.kind.node_name(), n.is_if_exists), {
    -kind: AlterKind, -is_if_exists: bool, !name: PathExpression, !actions: AlterActionList,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlterKind {
    Table,
    View,
    MaterializedView,
    ApproxView,
    Schema,
    ExternalSchema,
    Database,
    Connection,
    Model,
    Sequence,
}

affixed_labels!(AlterKind, pub fn node_name, "Alter", "Statement", [
    Table, View, MaterializedView, ApproxView, Schema, ExternalSchema, Database,
    Connection, Model, Sequence
]);

node!(AlterIndexStatement label: |n| if_exists_label("AlterIndexStatement", n.is_if_exists), {
    -index_type: IndexType, -is_if_exists: bool, !name: PathExpression,
    ?table_name: PathExpression, !actions: AlterActionList,
});

node!(AlterActionList { ..actions: AlterAction });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterAction {
    SetOptions {
        options: OptionsList,
        span: Span,
    },
    SetCollate {
        collate: Collate,
        span: Span,
    },
    SetAs {
        body: Expr,
        span: Span,
    },
    SetCondition {
        condition: Expr,
        span: Span,
    },
    AddColumn(Box<AddColumnAction>),
    DropColumn {
        is_if_exists: bool,
        name: Identifier,
        span: Span,
    },
    RenameColumn {
        is_if_exists: bool,
        name: Identifier,
        new_name: Identifier,
        span: Span,
    },
    AlterColumn(Box<AlterColumnAction>),
    AddConstraint {
        is_if_not_exists: bool,
        constraint: Box<TableConstraint>,
        span: Span,
    },
    DropConstraint {
        is_if_exists: bool,
        name: Identifier,
        span: Span,
    },
    DropPrimaryKey {
        is_if_exists: bool,
        span: Span,
    },
    AlterConstraint {
        is_if_exists: bool,
        name: Identifier,
        kind: AlterConstraintKind,
        span: Span,
    },
    RenameTo {
        name: PathExpression,
        span: Span,
    },
    Rebuild {
        span: Span,
    },
    GrantTo(GrantToClause),
    FilterUsing(FilterUsingClause),
    RevokeFrom(RevokeFromClause),
    RestrictTo(RestrictToClause),
    AddToRestricteeList(AddToRestricteeListClause),
    RemoveFromRestricteeList(RemoveFromRestricteeListClause),
    AddSubEntity(Box<AddSubEntityAction>),
    AlterSubEntity(Box<AlterSubEntityAction>),
    DropSubEntity {
        entity_type: Identifier,
        is_if_exists: bool,
        name: Identifier,
        span: Span,
    },
}

impl Dump for AlterAction {
    fn dump(&self, d: &mut Dumper) {
        match self {
            AlterAction::SetOptions { options, span } => {
                d.wrap("SetOptionsAction", *span, options);
            }
            AlterAction::SetCollate { collate, span } => {
                d.wrap("SetCollateClause", *span, collate);
            }
            AlterAction::SetAs { body, span } => {
                d.wrap("SetAsAction", *span, body);
            }
            AlterAction::SetCondition { condition, span } => {
                d.wrap("SetConditionAction", *span, condition);
            }
            AlterAction::AddColumn(a) => a.dump(d),
            AlterAction::DropColumn {
                is_if_exists,
                name,
                span,
            } => {
                d.wrap(
                    &if_exists_label("DropColumnAction", *is_if_exists),
                    *span,
                    name,
                );
            }
            AlterAction::RenameColumn {
                is_if_exists,
                name,
                new_name,
                span,
            } => {
                d.pair(
                    &if_exists_label("RenameColumnAction", *is_if_exists),
                    *span,
                    name,
                    new_name,
                );
            }
            AlterAction::AlterColumn(a) => a.dump(d),
            AlterAction::AddConstraint {
                is_if_not_exists,
                constraint,
                span,
            } => {
                let label = if *is_if_not_exists {
                    "AddConstraintAction(is_if_not_exists)"
                } else {
                    "AddConstraintAction"
                };
                d.wrap(label, *span, constraint);
            }
            AlterAction::DropConstraint {
                is_if_exists,
                name,
                span,
            } => {
                d.wrap(
                    &if_exists_label("DropConstraintAction", *is_if_exists),
                    *span,
                    name,
                );
            }
            AlterAction::DropPrimaryKey { is_if_exists, span } => {
                d.line(
                    &if_exists_label("DropPrimaryKeyAction", *is_if_exists),
                    *span,
                );
            }
            AlterAction::AlterConstraint {
                is_if_exists,
                name,
                kind,
                span,
            } => {
                d.line(&if_exists_label(kind.node_name(), *is_if_exists), *span);
                d.child(|d| {
                    name.dump(d);
                    if let AlterConstraintKind::SetOptions(options) = kind {
                        options.dump(d);
                    }
                });
            }
            AlterAction::RenameTo { name, span } => {
                d.wrap("RenameToClause", *span, name);
            }
            AlterAction::Rebuild { span } => d.line("RebuildAction", *span),
            AlterAction::GrantTo(a) => a.dump(d),
            AlterAction::FilterUsing(a) => a.dump(d),
            AlterAction::RevokeFrom(a) => a.dump(d),
            AlterAction::RestrictTo(a) => a.dump(d),
            AlterAction::AddToRestricteeList(a) => a.dump(d),
            AlterAction::RemoveFromRestricteeList(a) => a.dump(d),
            AlterAction::AddSubEntity(a) => a.dump(d),
            AlterAction::AlterSubEntity(a) => a.dump(d),
            AlterAction::DropSubEntity {
                entity_type,
                is_if_exists,
                name,
                span,
            } => {
                d.pair(
                    &if_exists_label("DropSubEntityAction", *is_if_exists),
                    *span,
                    entity_type,
                    name,
                );
            }
        }
    }
}

node!(AddSubEntityAction label: |n| super::create::labelled(
    "AddSubEntityAction",
    if n.is_if_not_exists {
        &["is_if_not_exists"]
    } else {
        &[]
    },
), {
    !entity_type: Identifier, -is_if_not_exists: bool, !name: Identifier, ?options: OptionsList,
});

node!(AlterSubEntityAction label: |n| if_exists_label("AlterSubEntityAction", n.is_if_exists), {
    !entity_type: Identifier, -is_if_exists: bool, !name: Identifier, !action: Box<AlterAction>,
});

pub(super) fn if_exists_label(node: &str, is_if_exists: bool) -> String {
    super::create::labelled(node, if is_if_exists { &["is_if_exists"] } else { &[] })
}

node!(AddColumnAction label: |n| if n.is_if_not_exists {
    "AddColumnAction(is_if_not_exists)"
} else {
    "AddColumnAction"
}, {
    -is_if_not_exists: bool, !definition: ColumnDefinition, ?position: ColumnPosition, ?fill: Expr,
});

node!(ColumnPosition label: |n| if n.is_preceding {
    "ColumnPosition(PRECEDING)"
} else {
    "ColumnPosition(FOLLOWING)"
}, {
    -is_preceding: bool, !name: Identifier,
});

node!(AlterColumnAction label: |n| if_exists_label(n.kind.node_name(), n.is_if_exists), {
    -is_if_exists: bool, !name: Identifier, !kind: {AlterColumnKind},
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterColumnKind {
    SetDataType(Box<ColumnSchema>),
    SetOptions(OptionsList),
    SetDefault(Expr),
    DropDefault,
    DropNotNull,
    SetGenerated(GeneratedColumnInfo),
    DropGenerated,
}

dump_delegating!(AlterColumnKind {
    SetDataType, SetOptions, SetDefault, SetGenerated
} else |d| {
    AlterColumnKind::DropDefault | AlterColumnKind::DropNotNull | AlterColumnKind::DropGenerated => {}
});

impl AlterColumnKind {
    fn node_name(&self) -> &'static str {
        match self {
            AlterColumnKind::SetDataType(_) => "AlterColumnTypeAction",
            AlterColumnKind::SetOptions(_) => "AlterColumnOptionsAction",
            AlterColumnKind::SetDefault(_) => "AlterColumnSetDefaultAction",
            AlterColumnKind::DropDefault => "AlterColumnDropDefaultAction",
            AlterColumnKind::DropNotNull => "AlterColumnDropNotNullAction",
            AlterColumnKind::SetGenerated(_) => "AlterColumnSetGeneratedAction",
            AlterColumnKind::DropGenerated => "AlterColumnDropGeneratedAction",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterConstraintKind {
    Enforcement,
    SetOptions(OptionsList),
}

impl AlterConstraintKind {
    fn node_name(&self) -> &'static str {
        match self {
            AlterConstraintKind::Enforcement => "AlterConstraintEnforcementAction",
            AlterConstraintKind::SetOptions(_) => "AlterConstraintSetOptionsAction",
        }
    }
}
