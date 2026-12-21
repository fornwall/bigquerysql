use super::node::{Kind as _, node};
use super::{
    AddToRestricteeListClause, Collate, ColumnDefinition, ColumnSchema, Expr, FilterUsingClause,
    GeneratedColumnInfo, GrantToClause, Identifier, IndexType, OptionsList, PathExpression,
    RemoveFromRestricteeListClause, RestrictToClause, RevokeFromClause, TableConstraint,
};

node! {
    /// `ALTER object_kind [IF EXISTS] name action, ...`, such as `ALTER TABLE t ADD COLUMN c INT64`.
    AlterStatement {
        -kind: AlterKind, +is_if_exists: bool, name: PathExpression, actions: AlterActionList,
    } as kind.node_name(),
}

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

impl AlterKind {
    /// The syntax node name of this kind's statement, such as `"AlterTableStatement"`.
    pub fn node_name(self) -> String {
        format!("Alter{self:?}Statement")
    }
}

node! {
    /// `ALTER [SEARCH | VECTOR] INDEX [IF EXISTS] name [ON table] action, ...`.
    AlterIndexStatement {
        -index_type: IndexType, +is_if_exists: bool, name: PathExpression,
        table_name: Option<PathExpression>, actions: AlterActionList,
    },
    /// The comma-separated actions of an `ALTER` statement.
    list AlterActionList { AlterAction },
    /// One action of an `ALTER` statement.
    enum AlterAction {
        /// `SET OPTIONS (...)`.
        SetOptions { options: OptionsList } as "SetOptionsAction",
        /// `SET DEFAULT COLLATE collation`.
        SetCollate { collate: Collate } as "SetCollateClause",
        /// `SET AS body`, where the body is a string or `JSON` literal.
        SetAs { body: Expr } as "SetAsAction",
        /// `SET CONDITION (expression)` of a data policy.
        SetCondition { condition: Expr } as "SetConditionAction",
        /// `ADD COLUMN ...`.
        AddColumn(Box<AddColumnAction>),
        /// `DROP COLUMN [IF EXISTS] name`.
        DropColumn {
            +is_if_exists: bool,
            name: Identifier,
        } as "DropColumnAction",
        /// `RENAME COLUMN [IF EXISTS] name TO new_name`.
        RenameColumn {
            +is_if_exists: bool,
            name: Identifier,
            new_name: Identifier,
        } as "RenameColumnAction",
        /// `ALTER COLUMN ...`.
        AlterColumn(Box<AlterColumnAction>),
        /// `ADD [CONSTRAINT [IF NOT EXISTS] name] constraint`.
        AddConstraint {
            +is_if_not_exists: bool,
            constraint: Box<TableConstraint>,
        } as "AddConstraintAction",
        /// `DROP CONSTRAINT [IF EXISTS] name`.
        DropConstraint {
            +is_if_exists: bool,
            name: Identifier,
        } as "DropConstraintAction",
        /// `DROP PRIMARY KEY [IF EXISTS]`.
        DropPrimaryKey { +is_if_exists: bool } as "DropPrimaryKeyAction",
        /// `ALTER CONSTRAINT [IF EXISTS] name ...`.
        AlterConstraint {
            +is_if_exists: bool,
            name: Identifier,
            kind: AlterConstraintKind,
        } as format!("AlterConstraint{}Action", kind.name()),
        /// `RENAME TO new_name`.
        RenameTo { name: PathExpression } as "RenameToClause",
        /// `REBUILD`.
        Rebuild {} as "RebuildAction",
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
            +is_if_exists: bool,
            name: Identifier,
        } as "DropSubEntityAction",
    },
    /// `ADD sub_entity_type [IF NOT EXISTS] name [OPTIONS (...)]` of a generic entity.
    AddSubEntityAction {
        entity_type: Identifier, +is_if_not_exists: bool, name: Identifier,
        options: Option<OptionsList>,
    },
    /// `ALTER sub_entity_type [IF EXISTS] name action` of a generic entity.
    AlterSubEntityAction {
        entity_type: Identifier, +is_if_exists: bool, name: Identifier, action: Box<AlterAction>,
    },
    /// `ADD COLUMN [IF NOT EXISTS] column_definition [{PRECEDING | FOLLOWING} column]
    /// [FILL USING expression]`.
    AddColumnAction {
        +is_if_not_exists: bool, definition: ColumnDefinition, position: Option<ColumnPosition>,
        fill: Option<Expr>,
    },
    /// `PRECEDING column` or `FOLLOWING column` of `ADD COLUMN`.
    ColumnPosition { -is_preceding: bool, name: Identifier } as if *is_preceding {
        "ColumnPosition(PRECEDING)"
    } else {
        "ColumnPosition(FOLLOWING)"
    },
    /// `ALTER COLUMN [IF EXISTS] name change`.
    AlterColumnAction {
        +is_if_exists: bool, name: Identifier, kind: AlterColumnKind,
    } as format!("AlterColumn{}Action", kind.name()),
    /// The change an [`AlterColumnAction`] makes.
    kind AlterColumnKind {
        /// `SET DATA TYPE column_schema`
        SetDataType(Box<ColumnSchema>) as "Type",
        /// `SET OPTIONS (...)`
        SetOptions(OptionsList) as "Options",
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
    },
    /// The change an `ALTER CONSTRAINT` action makes.
    kind AlterConstraintKind {
        /// `ENFORCED` or `NOT ENFORCED`; the tree does not record which.
        Enforcement,
        /// `SET OPTIONS (...)`
        SetOptions(OptionsList),
    },
}
