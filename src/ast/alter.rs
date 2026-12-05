#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, affixed_labels, dump_delegating, node};
use super::{
    AddToRestricteeListClause, Collate, ColumnDefinition, ColumnSchema, Expr, FilterUsingClause,
    GeneratedColumnInfo, GrantToClause, Identifier, IndexType, OptionsList, PathExpression,
    RemoveFromRestricteeListClause, RestrictToClause, RevokeFromClause, TableConstraint,
};
use crate::error::Span;

node!(
    /// `ALTER object_kind [IF EXISTS] name action, ...`, such as `ALTER TABLE t ADD COLUMN c INT64`.
    AlterStatement label: |n| if_exists_label(n.kind.node_name(), n.is_if_exists), {
        -kind: AlterKind, -is_if_exists: bool, !name: PathExpression, !actions: AlterActionList,
    }
);

/// The kind of object an [`AlterStatement`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlterKind {
    /// `ALTER TABLE`
    Table,
    /// `ALTER VIEW`
    View,
    /// `ALTER MATERIALIZED VIEW`
    MaterializedView,
    /// `ALTER APPROX VIEW`
    ApproxView,
    /// `ALTER SCHEMA`
    Schema,
    /// `ALTER EXTERNAL SCHEMA`
    ExternalSchema,
    /// `ALTER DATABASE`
    Database,
    /// `ALTER CONNECTION`
    Connection,
    /// `ALTER MODEL`
    Model,
    /// `ALTER SEQUENCE`
    Sequence,
}

affixed_labels!(
    AlterKind,
    /// The statement's syntax node name, such as `"AlterTableStatement"`, for messages.
    pub fn node_name, "Alter", "Statement", [
        Table, View, MaterializedView, ApproxView, Schema, ExternalSchema, Database,
        Connection, Model, Sequence
    ]
);

node!(
    /// `ALTER [SEARCH | VECTOR] INDEX [IF EXISTS] name [ON table] action, ...`.
    AlterIndexStatement
    label: |n| if_exists_label("AlterIndexStatement", n.is_if_exists), {
        -index_type: IndexType, -is_if_exists: bool, !name: PathExpression,
        ?table_name: PathExpression, !actions: AlterActionList,
    }
);

node!(
    /// The comma-separated actions of an `ALTER` statement.
    AlterActionList { ..actions: AlterAction }
);

/// One action of an `ALTER` statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterAction {
    /// `SET OPTIONS (...)`.
    SetOptions { options: OptionsList, span: Span },
    /// `SET DEFAULT COLLATE collation`.
    SetCollate { collate: Collate, span: Span },
    /// `SET AS body`, where the body is a string or `JSON` literal.
    SetAs { body: Expr, span: Span },
    /// `SET CONDITION (expression)` of a data policy.
    SetCondition { condition: Expr, span: Span },
    /// `ADD COLUMN ...`.
    AddColumn(Box<AddColumnAction>),
    /// `DROP COLUMN [IF EXISTS] name`.
    DropColumn {
        is_if_exists: bool,
        name: Identifier,
        span: Span,
    },
    /// `RENAME COLUMN [IF EXISTS] name TO new_name`.
    RenameColumn {
        is_if_exists: bool,
        name: Identifier,
        new_name: Identifier,
        span: Span,
    },
    /// `ALTER COLUMN ...`.
    AlterColumn(Box<AlterColumnAction>),
    /// `ADD [CONSTRAINT [IF NOT EXISTS] name] constraint`.
    AddConstraint {
        is_if_not_exists: bool,
        constraint: Box<TableConstraint>,
        span: Span,
    },
    /// `DROP CONSTRAINT [IF EXISTS] name`.
    DropConstraint {
        is_if_exists: bool,
        name: Identifier,
        span: Span,
    },
    /// `DROP PRIMARY KEY [IF EXISTS]`.
    DropPrimaryKey { is_if_exists: bool, span: Span },
    /// `ALTER CONSTRAINT [IF EXISTS] name ...`.
    AlterConstraint {
        is_if_exists: bool,
        name: Identifier,
        kind: AlterConstraintKind,
        span: Span,
    },
    /// `RENAME TO new_name`.
    RenameTo { name: PathExpression, span: Span },
    /// `REBUILD`.
    Rebuild { span: Span },
    /// `GRANT TO (...)` of a row access policy.
    GrantTo(GrantToClause),
    /// `FILTER USING (...)` of a row access policy.
    FilterUsing(FilterUsingClause),
    /// `REVOKE FROM ...` of a row access policy.
    RevokeFrom(RevokeFromClause),
    /// `RESTRICT TO (...)` of a privilege restriction.
    RestrictTo(RestrictToClause),
    /// `ADD [IF NOT EXISTS] (...)` to a privilege restriction's restrictee list.
    AddToRestricteeList(AddToRestricteeListClause),
    /// `REMOVE [IF EXISTS] (...)` from a privilege restriction's restrictee list.
    RemoveFromRestricteeList(RemoveFromRestricteeListClause),
    /// `ADD sub_entity_type ...` of a generic entity.
    AddSubEntity(Box<AddSubEntityAction>),
    /// `ALTER sub_entity_type ...` of a generic entity.
    AlterSubEntity(Box<AlterSubEntityAction>),
    /// `DROP sub_entity_type [IF EXISTS] name` of a generic entity.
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

node!(
    /// `ADD sub_entity_type [IF NOT EXISTS] name [OPTIONS (...)]` of a generic entity.
    AddSubEntityAction label: |n| super::create::labelled(
        "AddSubEntityAction",
        if n.is_if_not_exists {
            &["is_if_not_exists"]
        } else {
            &[]
        },
    ), {
        !entity_type: Identifier, -is_if_not_exists: bool, !name: Identifier,
        ?options: OptionsList,
    }
);

node!(
    /// `ALTER sub_entity_type [IF EXISTS] name action` of a generic entity.
    AlterSubEntityAction
    label: |n| if_exists_label("AlterSubEntityAction", n.is_if_exists), {
        !entity_type: Identifier, -is_if_exists: bool, !name: Identifier,
        !action: Box<AlterAction>,
    }
);

pub(super) fn if_exists_label(node: &str, is_if_exists: bool) -> String {
    super::create::labelled(node, if is_if_exists { &["is_if_exists"] } else { &[] })
}

node!(
    /// `ADD COLUMN [IF NOT EXISTS] column_definition [{PRECEDING | FOLLOWING} column]
    /// [FILL USING expression]`.
    AddColumnAction label: |n| if n.is_if_not_exists {
        "AddColumnAction(is_if_not_exists)"
    } else {
        "AddColumnAction"
    }, {
        -is_if_not_exists: bool, !definition: ColumnDefinition, ?position: ColumnPosition,
        ?fill: Expr,
    }
);

node!(
    /// `PRECEDING column` or `FOLLOWING column` of `ADD COLUMN`.
    ColumnPosition label: |n| if n.is_preceding {
        "ColumnPosition(PRECEDING)"
    } else {
        "ColumnPosition(FOLLOWING)"
    }, {
        -is_preceding: bool, !name: Identifier,
    }
);

node!(
    /// `ALTER COLUMN [IF EXISTS] name change`.
    AlterColumnAction label: |n| if_exists_label(n.kind.node_name(), n.is_if_exists), {
        -is_if_exists: bool, !name: Identifier, !kind: {AlterColumnKind},
    }
);

/// The change an [`AlterColumnAction`] makes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterColumnKind {
    /// `SET DATA TYPE column_schema`
    SetDataType(Box<ColumnSchema>),
    /// `SET OPTIONS (...)`
    SetOptions(OptionsList),
    /// `SET DEFAULT expression`
    SetDefault(Expr),
    /// `DROP DEFAULT`
    DropDefault,
    /// `DROP NOT NULL`
    DropNotNull,
    /// `SET GENERATED ...`
    SetGenerated(GeneratedColumnInfo),
    /// `DROP GENERATED`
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

/// The change an `ALTER CONSTRAINT` action makes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AlterConstraintKind {
    /// `ENFORCED` or `NOT ENFORCED`; the tree does not record which.
    Enforcement,
    /// `SET OPTIONS (...)`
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
