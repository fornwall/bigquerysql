use super::*;
use crate::catalog::{Column, Table};
use crate::labelled_enum::labelled_enum;
use crate::types::{Collation, CollationName, Type};
use std::sync::Arc;

labelled_enum! {
    /// `CREATE`, `CREATE OR REPLACE` or `CREATE ... IF NOT EXISTS`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum CreateMode {
        #[default]
        CreateDefault => "CREATE_DEFAULT",
        CreateOrReplace => "CREATE_OR_REPLACE",
        CreateIfNotExists => "CREATE_IF_NOT_EXISTS",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// The scope modifier of a `CREATE`, such as `TEMP`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum CreateScope {
        #[default]
        CreateDefaultScope => "CREATE_DEFAULT_SCOPE",
        CreatePrivate => "CREATE_PRIVATE",
        CreatePublic => "CREATE_PUBLIC",
        CreateTemp => "CREATE_TEMP",
    }
    pub fn label(self) -> &'static str;
}

/// A column a DDL statement declares.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ColumnDefinition {
    pub name: String,
    pub ty: Type,
    /// Collation, `NOT NULL`, options and type parameters, per nesting level.
    pub annotations: Option<ColumnAnnotations>,
    /// The column as the statement's other expressions reference it.
    pub column: ResolvedColumn,
    pub default_value: Option<ColumnDefaultValue>,
}

/// A column's `DEFAULT` expression.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ColumnDefaultValue {
    pub expression: Expr,
    /// The expression's text as written.
    pub sql: String,
}

/// Annotations of a column or, through `child_list`, of its nested fields
/// and array elements.
#[derive(Debug, Clone, Default, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ColumnAnnotations {
    pub collation_name: CollationName,
    pub not_null: bool,
    pub option_list: Vec<ResolvedOption>,
    pub child_list: Vec<ColumnAnnotations>,
    pub type_parameters: crate::types::TypeParameters,
}

/// A `PRIMARY KEY` constraint.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PrimaryKey {
    /// The key columns, as indexes into the table's columns; `column_name_list`
    /// names them as written.
    pub column_offset_list: Vec<usize>,
    pub option_list: Vec<ResolvedOption>,
    /// Whether the key was declared `NOT ENFORCED`.
    pub unenforced: bool,
    /// The constraint's name; empty when unnamed.
    pub constraint_name: String,
    pub column_name_list: Vec<String>,
}

/// A `FOREIGN KEY` constraint.
///
/// Equality compares the referenced table by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ForeignKey {
    pub constraint_name: String,
    /// The referencing columns, as indexes into the constrained table's columns.
    pub referencing_column_offset_list: Vec<usize>,
    pub referenced_table: Arc<dyn Table>,
    /// The referenced table's path as written, rendered as SQL.
    pub referenced_written_path: Box<str>,
    /// The referenced columns, as indexes into [`Table::columns`].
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
    /// The `MATCH` mode of a foreign key.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum ForeignKeyMatchMode {
        #[default]
        Simple => "SIMPLE",
        Full => "FULL",
        NotDistinct => "NOT_DISTINCT",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// A foreign key's `ON UPDATE` or `ON DELETE` action.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum ForeignKeyActionOperation {
        #[default]
        NoAction => "NO_ACTION",
        Restrict => "RESTRICT",
        Cascade => "CASCADE",
        SetNull => "SET_NULL",
    }
    pub fn label(self) -> &'static str;
}

/// What every table-creating statement declares about the new table.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateTableBase {
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    /// The `DEFAULT COLLATE` of the table.
    pub collation_name: CollationName,
    pub option_list: Vec<ResolvedOption>,
    pub column_definition_list: Vec<ColumnDefinition>,
    pub pseudo_column_list: Vec<ResolvedColumn>,
    pub primary_key: Option<PrimaryKey>,
    pub foreign_key_list: Vec<ForeignKey>,
    pub is_value_table: bool,
    /// The `WITH CONNECTION` clause.
    pub connection: Option<Connection>,
    /// The `LIKE` table whose schema the new table copies.
    pub like_table: Option<LikeTable>,
}

/// The source table of `CREATE TABLE ... LIKE`.
///
/// Equality compares the table by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct LikeTable {
    pub table: Arc<dyn crate::catalog::Table>,
    /// The table's path as written, rendered as SQL.
    pub written_path: Box<str>,
}

impl PartialEq for LikeTable {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.table, &other.table) && self.written_path == other.written_path
    }
}

/// A catalog connection a statement names with `WITH CONNECTION` or `REMOTE WITH CONNECTION`.
///
/// Equality compares the connection by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct Connection {
    pub connection: Arc<dyn crate::catalog::Connection>,
}

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.connection, &other.connection)
    }
}

/// The `WITH PARTITION COLUMNS` clause of `CREATE EXTERNAL TABLE`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WithPartitionColumns {
    pub column_definition_list: Vec<ColumnDefinition>,
}

/// A `CREATE TABLE` statement without `AS SELECT`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    /// The source of `CREATE TABLE ... CLONE`.
    pub clone_from: Option<Box<Scan>>,
    /// The source of `CREATE TABLE ... COPY`.
    pub copy_from: Option<Box<Scan>>,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
}

/// A `CREATE TABLE ... AS SELECT` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateTableAsSelectStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
    /// The query's columns, in table column order.
    pub output_column_list: Vec<OutputColumn>,
    pub query: Scan,
}

/// A `CREATE EXTERNAL TABLE` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateExternalTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateTableBase,
    pub with_partition_columns: Option<WithPartitionColumns>,
}

/// A `CREATE MODEL` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateModelStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
    pub output_column_list: Vec<OutputColumn>,
    /// The training query of `AS (query)`.
    pub query: Option<Scan>,
    /// The named queries of `AS (alias AS (query), ...)`.
    pub aliased_query_list: Vec<CreateModelAliasedQuery>,
    /// The `INPUT(...)` columns.
    pub input_column_definition_list: Vec<ColumnDefinition>,
    /// The `OUTPUT(...)` columns.
    pub output_column_definition_list: Vec<ColumnDefinition>,
    /// Whether the model was declared `REMOTE`.
    pub is_remote: bool,
    pub connection: Option<Connection>,
}

/// One named training query of a `CREATE MODEL`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateModelAliasedQuery {
    pub alias: String,
    pub query: Scan,
    pub output_column_list: Vec<OutputColumn>,
}

/// What `CREATE VIEW` and `CREATE MATERIALIZED VIEW` declare about the view.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateViewBase {
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
    pub output_column_list: Vec<OutputColumn>,
    /// Whether the statement lists the view's column names.
    pub has_explicit_columns: bool,
    /// The view's query; `None` for a materialized view replica.
    pub query: Option<Scan>,
    /// The view's query text as written.
    pub sql: String,
    pub sql_security: SqlSecurity,
    pub is_value_table: bool,
    pub recursive: bool,
    pub column_definition_list: Vec<ColumnDefinition>,
}

/// A `CREATE VIEW` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateViewBase,
}

/// A `CREATE MATERIALIZED VIEW` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateMaterializedViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub base: CreateViewBase,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
    /// The source of `AS REPLICA OF`.
    pub replica_source: Option<TableScan>,
}

labelled_enum! {
    /// A routine's or view's `SQL SECURITY`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum SqlSecurity {
        #[default]
        Unspecified => "SQL_SECURITY_UNSPECIFIED",
        Definer => "SQL_SECURITY_DEFINER",
        Invoker => "SQL_SECURITY_INVOKER",
    }
    pub fn label(self) -> &'static str;
}

/// A `CREATE SNAPSHOT TABLE` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateSnapshotTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    /// The table the snapshot clones.
    pub clone_from: Scan,
    pub option_list: Vec<ResolvedOption>,
}

/// A `CREATE SCHEMA` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateSchemaStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    /// The `DEFAULT COLLATE` of the schema.
    pub collation_name: CollationName,
    pub option_list: Vec<ResolvedOption>,
}

/// The signature a `CREATE FUNCTION` declares.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ScalarFunctionSignature {
    pub arguments: Vec<ScalarFunctionSignatureArgument>,
    pub result: ScalarFunctionSignatureType,
}

/// One parameter of a `CREATE FUNCTION`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ScalarFunctionSignatureArgument {
    pub name: String,
    pub ty: ScalarFunctionSignatureType,
    /// Whether an aggregate function's parameter was declared `NOT AGGREGATE`.
    pub is_not_aggregate: bool,
}

/// A parameter or result type of a `CREATE FUNCTION`: concrete or `ANY TYPE`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum ScalarFunctionSignatureType {
    Concrete(Type),
    AnyType,
}

labelled_enum! {
    /// How a routine's body may use an argument: per row (`SCALAR`), aggregated
    /// across rows (`AGGREGATE`), or constant across a group (`NOT_AGGREGATE`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum ArgumentKind {
        #[default]
        Scalar => "SCALAR",
        Aggregate => "AGGREGATE",
        NotAggregate => "NOT_AGGREGATE",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// A function's declared determinism, such as `DETERMINISTIC`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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

/// A `CREATE FUNCTION` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    /// Whether the statement declares `RETURNS`.
    pub has_explicit_return_type: bool,
    pub return_type: Type,
    pub signature: ScalarFunctionSignature,
    /// Whether this is `CREATE AGGREGATE FUNCTION`.
    pub is_aggregate: bool,
    /// `SQL` for a SQL body, otherwise the written `LANGUAGE`, such as `js`.
    pub language: String,
    /// The body text: the SQL expression or the other language's code.
    pub code: String,
    /// The aggregate calls of an aggregate SQL function's body.
    pub aggregate_expression_list: Vec<ComputedColumn>,
    /// The resolved body of a SQL function; `None` for other languages and
    /// for templated (`ANY TYPE`) functions.
    pub function_expression: Option<Expr>,
    pub option_list: Vec<ResolvedOption>,
    pub sql_security: SqlSecurity,
    pub determinism_level: DeterminismLevel,
}

/// A `CREATE TABLE FUNCTION` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateTableFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub argument_name_list: Vec<String>,
    pub signature: crate::catalog::TableValuedFunctionSignature,
    /// Whether the statement declares `RETURNS TABLE<...>`.
    pub has_explicit_return_schema: bool,
    pub option_list: Vec<ResolvedOption>,
    /// `SQL` for a query body, otherwise the written `LANGUAGE`, or
    /// `UNDECLARED` when neither is present.
    pub language: String,
    /// The body text: the query or the other language's code.
    pub code: String,
    /// The resolved query body; `None` without one and for templated functions.
    pub query: Option<Scan>,
    pub output_column_list: Vec<OutputColumn>,
    pub is_value_table: bool,
    pub sql_security: SqlSecurity,
}

labelled_enum! {
    /// A procedure parameter's `IN`, `OUT` or `INOUT`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum ProcedureArgumentMode {
        /// No mode was written, which means `IN`.
        #[default]
        NotSet => None,
        In => Some("IN"),
        Out => Some("OUT"),
        InOut => Some("INOUT"),
    }
    pub fn label(self) -> Option<&'static str>;
}

/// The type of a procedure parameter.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum ProcedureArgumentKind {
    Scalar(Type),
    /// `ANY TYPE`.
    AnyType,
    /// `ANY TABLE`.
    AnyTable,
    /// `TABLE<...>` with these columns.
    Relation(Vec<Column>),
}

/// One parameter of a procedure signature.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ProcedureSignatureArgument {
    pub name: String,
    pub mode: ProcedureArgumentMode,
    pub kind: ProcedureArgumentKind,
}

/// The parameters of a procedure.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ProcedureSignature {
    pub arguments: Vec<ProcedureSignatureArgument>,
}

/// A `CREATE PROCEDURE` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateProcedureStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub argument_name_list: Vec<String>,
    pub signature: ProcedureSignature,
    pub option_list: Vec<ResolvedOption>,
    /// The `BEGIN ... END` body text of a SQL procedure; empty otherwise.
    pub procedure_body: String,
    /// The `LANGUAGE` of a non-SQL procedure; empty for SQL.
    pub language: String,
    /// The code of a non-SQL procedure.
    pub code: String,
    pub external_security: SqlSecurity,
}

/// A `CREATE ROW ACCESS POLICY` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateRowAccessPolicyStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub create_mode: CreateMode,
    pub name: String,
    pub target_name_path: Vec<String>,
    /// The `GRANT TO` principals, as string expressions.
    pub grantee_expr_list: Vec<Expr>,
    /// The table the policy filters, whose columns the predicate reads.
    pub table_scan: TableScan,
    /// The `FILTER USING` predicate.
    pub predicate: Expr,
    /// The predicate's text as written.
    pub predicate_str: String,
}

/// A `DROP ROW ACCESS POLICY` or `DROP ALL ROW ACCESS POLICIES` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropRowAccessPolicyStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_drop_all: bool,
    pub is_if_exists: bool,
    pub name: String,
    pub target_name_path: Vec<String>,
}

/// A `DROP` of a table, view, schema, model, connection or other object
/// without a dedicated drop statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropStmt {
    pub hint_list: Vec<ResolvedOption>,
    /// The object kind, such as `TABLE` or `SCHEMA`.
    pub object_type: String,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
    pub drop_mode: DropMode,
}

/// A `DROP FUNCTION` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
    /// The parameter types the statement lists to pick an overload.
    pub argument_types: Option<Vec<Type>>,
}

/// A `DROP TABLE FUNCTION` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropTableFunctionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

/// A `DROP MATERIALIZED VIEW` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropMaterializedViewStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

/// A `DROP SNAPSHOT TABLE` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropSnapshotTableStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name_path: Vec<String>,
}

labelled_enum! {
    /// A `DROP`'s `RESTRICT` or `CASCADE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum DropMode {
        #[default]
        Unspecified => "DROP_MODE_UNSPECIFIED",
        Restrict => "RESTRICT",
        Cascade => "CASCADE",
    }
    pub fn label(self) -> &'static str;
}

/// A `CREATE` of an object kind without a dedicated statement, such as a
/// reservation.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateEntityStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    /// The object kind as written.
    pub entity_type: String,
    /// The body given as JSON.
    pub entity_body_json: Option<String>,
    /// The body given as text.
    pub entity_body_text: Option<String>,
    pub option_list: Vec<ResolvedOption>,
}

/// An `ALTER` of an object kind without a dedicated statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterEntityStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub alter_action_list: Vec<AlterAction>,
    /// The object kind as written.
    pub entity_type: String,
    pub is_if_exists: bool,
}

/// A `CREATE SEARCH INDEX` or `CREATE VECTOR INDEX` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_mode: CreateMode,
    pub table_name_path: Vec<String>,
    pub table_scan: TableScan,
    pub index_type: IndexType,
    /// Whether the index covers `ALL COLUMNS`.
    pub index_all_columns: bool,
    pub index_item_list: Vec<IndexItem>,
    /// The `STORING(...)` columns.
    pub storing_expression_list: Vec<Expr>,
    pub option_list: Vec<ResolvedOption>,
}

/// One indexed column of a [`CreateIndexStmt`].
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct IndexItem {
    pub column_ref: Expr,
}

/// An `ALTER SEARCH INDEX` or `ALTER VECTOR INDEX` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub table_name_path: Vec<String>,
    pub index_type: IndexType,
    pub table_scan: Option<TableScan>,
    pub alter_action_list: Vec<AlterAction>,
    pub is_if_exists: bool,
}

/// A `DROP SEARCH INDEX` or `DROP VECTOR INDEX` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DropIndexStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
    pub name: String,
    pub table_name_path: Vec<String>,
    pub index_type: IndexType,
}

labelled_enum! {
    /// The kind of an index statement.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum IndexType {
        Search => "SEARCH",
        Vector => "VECTOR",
    }
    pub fn label(self) -> &'static str;
}

/// A `CREATE CONNECTION` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateConnectionStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_mode: CreateMode,
    pub option_list: Vec<ResolvedOption>,
}

/// A `CREATE EXTERNAL SCHEMA` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CreateExternalSchemaStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub create_scope: CreateScope,
    pub create_mode: CreateMode,
    pub connection: Option<Connection>,
    pub option_list: Vec<ResolvedOption>,
}

/// An `UNDROP SCHEMA` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct UndropStmt {
    pub hint_list: Vec<ResolvedOption>,
    /// The object kind as written, such as `SCHEMA`.
    pub schema_object_kind: String,
    pub name_path: Vec<String>,
    pub is_if_not_exists: bool,
    pub for_system_time_expr: Option<Expr>,
    pub option_list: Vec<ResolvedOption>,
}

/// An `ALTER` of a table, view, materialized view, schema, external schema,
/// connection or model.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterObjectStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub object: AlterObject,
    pub name_path: Vec<String>,
    pub alter_action_list: Vec<AlterAction>,
    pub is_if_exists: bool,
}

/// The object kind an [`AlterObjectStmt`] alters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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
    /// GoogleSQL's resolved node name for the statement, such as `AlterTableStmt`.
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

    /// The object kind as SQL writes it, such as `MATERIALIZED VIEW`.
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

    /// Whether an `ALTER` of this object kind may perform `action`.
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

/// An `ALTER TABLE` whose only action is `SET OPTIONS`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterTableSetOptionsStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub name_path: Vec<String>,
    pub option_list: Vec<ResolvedOption>,
    pub is_if_exists: bool,
}

/// One action of an `ALTER` statement.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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
    /// `REBUILD` of an index.
    Rebuild,
}

impl AlterAction {
    /// The action as SQL writes it, such as `ADD COLUMN`.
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

/// `ADD COLUMN`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AddColumnAction {
    pub is_if_not_exists: bool,
    pub column_definition: ColumnDefinition,
}

/// `ALTER COLUMN ... SET DEFAULT`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterColumnSetDefaultAction {
    pub is_if_exists: bool,
    pub column: String,
    pub default_value: ColumnDefaultValue,
}

/// `ALTER COLUMN ... SET DATA TYPE`, with the column's current and new type.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AlterColumnSetDataTypeAction {
    pub is_if_exists: bool,
    pub column: String,
    /// The column's current type; `None` when `IF EXISTS` names a missing column.
    pub existing_type: Option<Type>,
    pub existing_collation_names: crate::types::CollationNameTree,
    pub existing_type_parameters: crate::types::TypeParameterTree,
    pub updated_type: Type,
    pub updated_collation: Collation,
    pub updated_type_parameters: crate::types::TypeParameters,
    pub updated_type_parameter_tree: crate::types::TypeParameterTree,
    pub updated_annotations: Option<ColumnAnnotations>,
}

/// `ADD PRIMARY KEY` or `ADD CONSTRAINT ... FOREIGN KEY`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AddConstraintAction {
    pub is_if_not_exists: bool,
    pub constraint: Constraint,
    /// The altered table, when the catalog has it.
    pub table: Option<Arc<dyn Table>>,
}

/// A table constraint.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum Constraint {
    PrimaryKey(PrimaryKey),
    ForeignKey(ForeignKey),
}
