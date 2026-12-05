use super::*;
use crate::catalog::{Column, Table};
use crate::labelled_enum::labelled_enum;
use crate::types::{Collation, CollationName, Type};
use std::sync::Arc;

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum CreateMode {
        #[default]
        CreateDefault => "CREATE_DEFAULT",
        CreateOrReplace => "CREATE_OR_REPLACE",
        CreateIfNotExists => "CREATE_IF_NOT_EXISTS",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum CreateScope {
        #[default]
        CreateDefaultScope => "CREATE_DEFAULT_SCOPE",
        CreatePrivate => "CREATE_PRIVATE",
        CreatePublic => "CREATE_PUBLIC",
        CreateTemp => "CREATE_TEMP",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDefinition {
    pub name: String,
    pub ty: Type,
    pub annotations: Option<ColumnAnnotations>,
    pub column: ResolvedColumn,
    pub default_value: Option<ColumnDefaultValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDefaultValue {
    pub expression: Expr,
    pub sql: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnAnnotations {
    pub collation_name: CollationName,
    pub not_null: bool,
    pub option_list: Vec<ResolvedOption>,
    pub child_list: Vec<ColumnAnnotations>,
    pub type_parameters: crate::types::TypeParameters,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrimaryKey {
    pub column_offset_list: Vec<usize>,
    pub option_list: Vec<ResolvedOption>,
    pub unenforced: bool,
    pub constraint_name: String,
    pub column_name_list: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ForeignKey {
    pub constraint_name: String,
    pub referencing_column_offset_list: Vec<usize>,
    pub referenced_table: Arc<dyn Table>,
    pub referenced_written_path: Box<str>,
    pub referenced_column_offset_list: Vec<usize>,
    pub match_mode: ForeignKeyMatchMode,
    pub update_action: ForeignKeyActionOperation,
    pub delete_action: ForeignKeyActionOperation,
    pub enforced: bool,
    pub option_list: Vec<ResolvedOption>,
    pub referencing_column_list: Vec<String>,
}

impl PartialEq for ForeignKey {
    fn eq(&self, other: &Self) -> bool {
        let ForeignKey {
            constraint_name: a_name,
            referencing_column_offset_list: a_referencing,
            referenced_table: a_table,
            referenced_written_path: a_written,
            referenced_column_offset_list: a_referenced,
            match_mode: a_match,
            update_action: a_update,
            delete_action: a_delete,
            enforced: a_enforced,
            option_list: a_options,
            referencing_column_list: a_names,
        } = self;
        let ForeignKey {
            constraint_name: b_name,
            referencing_column_offset_list: b_referencing,
            referenced_table: b_table,
            referenced_written_path: b_written,
            referenced_column_offset_list: b_referenced,
            match_mode: b_match,
            update_action: b_update,
            delete_action: b_delete,
            enforced: b_enforced,
            option_list: b_options,
            referencing_column_list: b_names,
        } = other;
        Arc::ptr_eq(a_table, b_table)
            && a_written == b_written
            && a_name == b_name
            && a_referencing == b_referencing
            && a_referenced == b_referenced
            && a_match == b_match
            && a_update == b_update
            && a_delete == b_delete
            && a_enforced == b_enforced
            && a_options == b_options
            && a_names == b_names
    }
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ForeignKeyMatchMode {
        #[default]
        Simple => "SIMPLE",
        Full => "FULL",
        NotDistinct => "NOT_DISTINCT",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ForeignKeyActionOperation {
        #[default]
        NoAction => "NO_ACTION",
        Restrict => "RESTRICT",
        Cascade => "CASCADE",
        SetNull => "SET_NULL",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTableBase {
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub collation_name: CollationName,
    pub option_list: Vec<ResolvedOption>,
    pub column_definition_list: Vec<ColumnDefinition>,
    pub pseudo_column_list: Vec<ResolvedColumn>,
    pub primary_key: Option<PrimaryKey>,
    pub foreign_key_list: Vec<ForeignKey>,
    pub is_value_table: bool,
    pub connection: Option<Connection>,
    pub like_table: Option<LikeTable>,
}

#[derive(Debug, Clone)]
pub struct LikeTable {
    pub table: Arc<dyn crate::catalog::Table>,
    pub written_path: Box<str>,
}

impl PartialEq for LikeTable {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.table, &other.table) && self.written_path == other.written_path
    }
}

#[derive(Debug, Clone)]
pub struct Connection {
    pub connection: Arc<dyn crate::catalog::Connection>,
}

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.connection, &other.connection)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WithPartitionColumns {
    pub column_definition_list: Vec<ColumnDefinition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    pub clone_from: Option<Box<Scan>>,
    pub copy_from: Option<Box<Scan>>,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTableAsSelectStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
    pub output_column_list: Vec<OutputColumn>,
    pub query: Scan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateExternalTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    pub with_partition_columns: Option<WithPartitionColumns>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateModelStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
    pub output_column_list: Vec<OutputColumn>,
    pub query: Option<Scan>,
    pub aliased_query_list: Vec<CreateModelAliasedQuery>,
    pub input_column_definition_list: Vec<ColumnDefinition>,
    pub output_column_definition_list: Vec<ColumnDefinition>,
    pub is_remote: bool,
    pub connection: Option<Connection>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateModelAliasedQuery {
    pub alias: String,
    pub query: Scan,
    pub output_column_list: Vec<OutputColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateViewBase {
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
    pub output_column_list: Vec<OutputColumn>,
    pub has_explicit_columns: bool,
    pub query: Option<Scan>,
    pub sql: String,
    pub sql_security: SqlSecurity,
    pub is_value_table: bool,
    pub recursive: bool,
    pub column_definition_list: Vec<ColumnDefinition>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateViewBase,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateMaterializedViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateViewBase,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
    pub replica_source: Option<TableScan>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum SqlSecurity {
        #[default]
        Unspecified => "SQL_SECURITY_UNSPECIFIED",
        Definer => "SQL_SECURITY_DEFINER",
        Invoker => "SQL_SECURITY_INVOKER",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateSnapshotTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub clone_from: Scan,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateSchemaStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub collation_name: CollationName,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScalarFunctionSignature {
    pub arguments: Vec<ScalarFunctionSignatureArgument>,
    pub result: ScalarFunctionSignatureType,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScalarFunctionSignatureArgument {
    pub name: String,
    pub ty: ScalarFunctionSignatureType,
    pub is_not_aggregate: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScalarFunctionSignatureType {
    Concrete(Type),
    AnyType,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub enum ArgumentKind {
        #[default]
        Scalar => "SCALAR",
        Aggregate => "AGGREGATE",
        NotAggregate => "NOT_AGGREGATE",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum DeterminismLevel {
        #[default]
        Unspecified => "DETERMINISM_UNSPECIFIED",
        Deterministic => "DETERMINISM_DETERMINISTIC",
        NotDeterministic => "DETERMINISM_NOT_DETERMINISTIC",
        Immutable => "DETERMINISM_IMMUTABLE",
        Stable => "DETERMINISM_STABLE",
        Volatile => "DETERMINISM_VOLATILE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub has_explicit_return_type: bool,
    pub return_type: Type,
    pub signature: ScalarFunctionSignature,
    pub is_aggregate: bool,
    pub language: String,
    pub code: String,
    pub aggregate_expression_list: Vec<ComputedColumn>,
    pub function_expression: Option<Expr>,
    pub option_list: Vec<ResolvedOption>,
    pub sql_security: SqlSecurity,
    pub determinism_level: DeterminismLevel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTableFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub argument_name_list: Vec<String>,
    pub signature: crate::catalog::TableValuedFunctionSignature,
    pub has_explicit_return_schema: bool,
    pub option_list: Vec<ResolvedOption>,
    pub language: String,
    pub code: String,
    pub query: Option<Scan>,
    pub output_column_list: Vec<OutputColumn>,
    pub is_value_table: bool,
    pub sql_security: SqlSecurity,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ProcedureArgumentMode {
        #[default]
        NotSet => None,
        In => Some("IN"),
        Out => Some("OUT"),
        InOut => Some("INOUT"),
    }
    pub fn label(self) -> Option<&'static str>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProcedureArgumentKind {
    Scalar(Type),
    AnyType,
    AnyTable,
    Relation(Vec<Column>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureSignatureArgument {
    pub name: String,
    pub mode: ProcedureArgumentMode,
    pub kind: ProcedureArgumentKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureSignature {
    pub arguments: Vec<ProcedureSignatureArgument>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateProcedureStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub argument_name_list: Vec<String>,
    pub signature: ProcedureSignature,
    pub option_list: Vec<ResolvedOption>,
    pub procedure_body: String,
    pub language: String,
    pub code: String,
    pub external_security: SqlSecurity,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateRowAccessPolicyStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub create_mode: CreateMode,
    pub name: String,
    pub target_name_path: Vec<String>,
    pub grantee_expr_list: Vec<Expr>,
    pub table_scan: TableScan,
    pub predicate: Expr,
    pub predicate_str: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropRowAccessPolicyStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_drop_all: bool,
    pub is_if_exists: bool,
    pub name: String,
    pub target_name_path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub object_type: String,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
    pub drop_mode: DropMode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
    pub argument_types: Option<Vec<Type>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropTableFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropMaterializedViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropSnapshotTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum DropMode {
        #[default]
        Unspecified => "DROP_MODE_UNSPECIFIED",
        Restrict => "RESTRICT",
        Cascade => "CASCADE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateEntityStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub entity_type: String,
    pub entity_body_json: Option<String>,
    pub entity_body_text: Option<String>,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterEntityStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub alter_action_list: Vec<AlterAction>,
    pub entity_type: String,
    pub is_if_exists: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_mode: CreateMode,
    pub table_name_path: Vec<String>,
    pub table_scan: TableScan,
    pub index_type: IndexType,
    pub index_all_columns: bool,
    pub index_item_list: Vec<IndexItem>,
    pub storing_expression_list: Vec<Expr>,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexItem {
    pub column_ref: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub table_name_path: Vec<String>,
    pub index_type: IndexType,
    pub table_scan: Option<TableScan>,
    pub alter_action_list: Vec<AlterAction>,
    pub is_if_exists: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name: String,
    pub table_name_path: Vec<String>,
    pub index_type: IndexType,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum IndexType {
        Search => "SEARCH",
        Vector => "VECTOR",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateConnectionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateExternalSchemaStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub connection: Option<Connection>,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UndropStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub schema_object_kind: String,
    pub name_path: Vec<String>,
    pub is_if_not_exists: bool,
    pub for_system_time_expr: Option<Expr>,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterObjectStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub object: AlterObject,
    pub name_path: Vec<String>,
    pub alter_action_list: Vec<AlterAction>,
    pub is_if_exists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlterObject {
    Table,
    View,
    MaterializedView,
    Schema,
    ExternalSchema,
    Connection,
    Model,
}

impl AlterObject {
    pub fn node_name(self) -> &'static str {
        match self {
            AlterObject::Table => "AlterTableStmt",
            AlterObject::View => "AlterViewStmt",
            AlterObject::MaterializedView => "AlterMaterializedViewStmt",
            AlterObject::Schema => "AlterSchemaStmt",
            AlterObject::ExternalSchema => "AlterExternalSchemaStmt",
            AlterObject::Connection => "AlterConnectionStmt",
            AlterObject::Model => "AlterModelStmt",
        }
    }

    pub fn written(self) -> &'static str {
        match self {
            AlterObject::Table => "TABLE",
            AlterObject::View => "VIEW",
            AlterObject::MaterializedView => "MATERIALIZED VIEW",
            AlterObject::Schema => "SCHEMA",
            AlterObject::ExternalSchema => "EXTERNAL SCHEMA",
            AlterObject::Connection => "CONNECTION",
            AlterObject::Model => "MODEL",
        }
    }

    pub fn admits(self, action: &AlterAction) -> bool {
        match action {
            AlterAction::SetOptions { .. } => true,
            AlterAction::AddConstraint(_)
            | AlterAction::DropConstraint { .. }
            | AlterAction::DropPrimaryKey { .. } => self != AlterObject::Model,
            AlterAction::SetCollate { .. } => {
                matches!(self, AlterObject::Table | AlterObject::Schema)
            }
            AlterAction::AlterColumnOptions { .. } => matches!(
                self,
                AlterObject::Table | AlterObject::View | AlterObject::MaterializedView
            ),
            AlterAction::AddColumn(_)
            | AlterAction::DropColumn { .. }
            | AlterAction::RenameColumn { .. }
            | AlterAction::RenameTo { .. }
            | AlterAction::AlterColumnDropNotNull { .. }
            | AlterAction::AlterColumnDropDefault { .. }
            | AlterAction::AlterColumnDropGenerated { .. }
            | AlterAction::AlterColumnSetDefault(_)
            | AlterAction::AlterColumnSetDataType(_) => self == AlterObject::Table,
            AlterAction::Rebuild => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterTableSetOptionsStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub option_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlterAction {
    SetOptions {
        option_list: Vec<ResolvedOption>,
    },
    AddConstraint(AddConstraintAction),
    DropConstraint {
        is_if_exists: bool,
        name: String,
    },
    DropPrimaryKey {
        is_if_exists: bool,
    },
    AddColumn(Box<AddColumnAction>),
    DropColumn {
        is_if_exists: bool,
        name: String,
    },
    RenameColumn {
        is_if_exists: bool,
        name: String,
        new_name: String,
    },
    RenameTo {
        new_path: Vec<String>,
    },
    SetCollate {
        collation_name: CollationName,
    },
    AlterColumnOptions {
        is_if_exists: bool,
        column: String,
        option_list: Vec<ResolvedOption>,
    },
    AlterColumnDropNotNull {
        is_if_exists: bool,
        column: String,
    },
    AlterColumnDropDefault {
        is_if_exists: bool,
        column: String,
    },
    AlterColumnDropGenerated {
        is_if_exists: bool,
        column: String,
    },
    AlterColumnSetDataType(Box<AlterColumnSetDataTypeAction>),
    AlterColumnSetDefault(Box<AlterColumnSetDefaultAction>),
    Rebuild,
}

impl AlterAction {
    pub fn written(&self) -> &'static str {
        match self {
            AlterAction::SetOptions { .. } => "SET OPTIONS",
            AlterAction::AddConstraint(_) => "ADD CONSTRAINT",
            AlterAction::DropConstraint { .. } => "DROP CONSTRAINT",
            AlterAction::DropPrimaryKey { .. } => "DROP PRIMARY KEY",
            AlterAction::AddColumn(_) => "ADD COLUMN",
            AlterAction::DropColumn { .. } => "DROP COLUMN",
            AlterAction::RenameColumn { .. } => "RENAME COLUMN",
            AlterAction::RenameTo { .. } => "RENAME TO",
            AlterAction::SetCollate { .. } => "SET DEFAULT COLLATE",
            AlterAction::AlterColumnOptions { .. } => "ALTER COLUMN SET OPTIONS",
            AlterAction::AlterColumnDropNotNull { .. } => "ALTER COLUMN DROP NOT NULL",
            AlterAction::AlterColumnDropDefault { .. } => "ALTER COLUMN DROP DEFAULT",
            AlterAction::AlterColumnDropGenerated { .. } => "ALTER COLUMN DROP GENERATED",
            AlterAction::AlterColumnSetDataType(_) => "ALTER COLUMN SET DATA TYPE",
            AlterAction::AlterColumnSetDefault(_) => "ALTER COLUMN SET DEFAULT",
            AlterAction::Rebuild => "REBUILD",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddColumnAction {
    pub is_if_not_exists: bool,
    pub column_definition: ColumnDefinition,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterColumnSetDefaultAction {
    pub is_if_exists: bool,
    pub column: String,
    pub default_value: ColumnDefaultValue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterColumnSetDataTypeAction {
    pub is_if_exists: bool,
    pub column: String,
    pub existing_type: Option<Type>,
    pub existing_collation_names: crate::types::CollationNameTree,
    pub existing_type_parameters: crate::types::TypeParameterTree,
    pub updated_type: Type,
    pub updated_collation: Collation,
    pub updated_type_parameters: crate::types::TypeParameters,
    pub updated_type_parameter_tree: crate::types::TypeParameterTree,
    pub updated_annotations: Option<ColumnAnnotations>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddConstraintAction {
    pub is_if_not_exists: bool,
    pub constraint: Constraint,
    pub table: Option<Arc<dyn Table>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Constraint {
    PrimaryKey(PrimaryKey),
    ForeignKey(ForeignKey),
}
