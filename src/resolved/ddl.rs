use super::*;
use crate::catalog::{Column, Table};
use crate::labelled_enum::labelled_enum;
use crate::types::TypeParameterTree;

tree_types! {
    /// A column a DDL statement declares.
    pub struct ColumnDefinition {
        pub name: String,
        pub ty: Type,
        /// Collation, `NOT NULL`, options and type parameters, per nesting level.
        pub annotations: Option<ColumnAnnotations>,
        /// The column as the statement's other expressions reference it.
        pub column: ResolvedColumn,
        pub default_value: Option<ColumnDefaultValue>,
        /// The sequence that fills the column, if it is an identity column.
        pub identity: Option<IdentityColumn>,
        /// The expression that generates the column, if it is a generated embedding column.
        pub generated: Option<GeneratedColumn>,
        /// Whether the column is `HIDDEN`, which BigQuery supports for no column.
        pub is_hidden: bool,
        /// The error for the type of a generated column or for the sequence that fills the column,
        /// if BigQuery does not support it.
        pub generation_error: Option<&'static str>,
    }

    /// `GENERATED ... AS IDENTITY (...)` of a column. BigQuery supports neither limits nor a cycle.
    pub struct IdentityColumn {
        pub generated_mode: GeneratedMode,
        pub start_with: i64,
        pub increment_by: i64,
    }

    /// `GENERATED ... AS (...)` of a column. BigQuery supports only a stored call of `AI.EMBED`,
    /// which it evaluates once a row is written.
    pub struct GeneratedColumn {
        pub expression: Expr,
        pub generated_mode: GeneratedMode,
        pub stored_mode: StoredMode,
    }

    /// A column's `DEFAULT` expression.
    pub struct ColumnDefaultValue {
        /// The expression in [`Catalog::request_option_time_zone`](crate::Catalog), in which
        /// BigQuery checks it when a statement defines the column. It is not what a row gets: that
        /// is `sql`, analyzed in the time zone of what writes the row.
        pub checked_expression: Expr,
        /// The expression's text as written.
        pub sql: String,
    }

    /// Annotations of a column or, through `child_list`, of its nested fields
    /// and array elements.
    #[derive(Default)]
    pub struct ColumnAnnotations {
        pub collation_name: Option<Cow<'static, str>>,
        pub not_null: bool,
        pub option_list: Vec<ResolvedOption>,
        pub child_list: Vec<ColumnAnnotations>,
        pub type_parameters: crate::types::TypeParameters,
    }

    /// A `PRIMARY KEY` constraint, which is `NOT ENFORCED` and has no name.
    pub struct PrimaryKey {
        /// The key columns, as indexes into the table's columns; `column_name_list`
        /// names them as written.
        pub column_offset_list: Vec<usize>,
        pub column_name_list: Vec<String>,
    }

    /// A `FOREIGN KEY` constraint, which is `NOT ENFORCED`.
    pub struct ForeignKey {
        pub constraint_name: String,
        /// The referencing columns, as indexes into the constrained table's columns.
        pub referencing_column_offset_list: Vec<usize>,
        pub referenced_table: Arc<dyn Table>,
        /// The referenced table's path in the statement, unquoted.
        pub referenced_path: Box<str>,
        /// The referenced columns, as indexes into [`SimpleTable::columns`](crate::SimpleTable::columns).
        pub referenced_column_offset_list: Vec<usize>,
        pub referencing_column_list: Vec<String>,
    }

    /// What every table-creating statement declares about the new table.
    pub struct CreateTableBase {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        /// The `DEFAULT COLLATE` of the table.
        pub collation_name: Option<Cow<'static, str>>,
        pub option_list: Vec<ResolvedOption>,
        pub column_definition_list: Vec<ColumnDefinition>,
        pub pseudo_column_list: Vec<ResolvedColumn>,
        pub primary_key: Option<PrimaryKey>,
        pub foreign_key_list: Vec<ForeignKey>,
        /// The connection that `WITH CONNECTION` names: the full name the catalog gives it, or
        /// `$connection_default`.
        pub connection: Option<String>,
        /// The `LIKE` table whose schema the new table copies.
        pub like_table: Option<LikeTable>,
    }

    /// The source table of `CREATE TABLE ... LIKE`.
    pub struct LikeTable {
        pub table: Arc<dyn Table>,
        /// The table's path in the statement, unquoted.
        pub path: Box<str>,
    }

    /// The `WITH PARTITION COLUMNS` clause of `CREATE EXTERNAL TABLE` or `LOAD DATA`.
    pub struct WithPartitionColumns {
        pub column_definition_list: Vec<ColumnDefinition>,
    }

    /// A `CREATE TABLE` statement.
    pub struct CreateTableStmt {
        pub base: CreateTableBase,
        pub partition_by_list: Vec<Expr>,
        pub cluster_by_list: Vec<Expr>,
        /// Where the rows of the table come from; `None` leaves it empty.
        pub source: Option<CreateTableSource>,
    }

    /// Where the rows of a created table come from.
    pub enum CreateTableSource {
        /// `CLONE`
        Clone(Box<TableScan>),
        /// `COPY`
        Copy(Box<TableScan>),
        /// `AS SELECT`, whose output columns are in the order of the table's.
        Query(QueryStmt),
    }

    /// A `CREATE EXTERNAL TABLE` statement.
    pub struct CreateExternalTableStmt {
        pub base: CreateTableBase,
        pub with_partition_columns: Option<WithPartitionColumns>,
    }

    /// A `CREATE MODEL` statement.
    pub struct CreateModelStmt {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        pub option_list: Vec<ResolvedOption>,
        /// The training query of `AS (query)`, with what a `TRANSFORM` clause computes from it.
        // SHORTCUT: predictions need the clause apart from the query, as GoogleSQL's
        // `transform_list` over `transform_input_column_list` holds it.
        pub query: Option<QueryStmt>,
        /// The named queries of `AS (alias AS (query), ...)`.
        pub aliased_query_list: Vec<CreateModelAliasedQuery>,
        /// The `INPUT(...)` columns.
        pub input_column_definition_list: Vec<ColumnDefinition>,
        /// The `OUTPUT(...)` columns.
        pub output_column_definition_list: Vec<ColumnDefinition>,
        /// Whether the model was declared `REMOTE`.
        pub is_remote: bool,
        pub connection: Option<String>,
    }

    /// One named training query of a `CREATE MODEL`.
    pub struct CreateModelAliasedQuery {
        pub alias: String,
        pub query: QueryStmt,
    }

    /// What `CREATE VIEW` and `CREATE MATERIALIZED VIEW` declare about the view.
    pub struct CreateViewBase {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        pub option_list: Vec<ResolvedOption>,
        /// Whether the statement lists the view's column names.
        pub has_explicit_columns: bool,
        pub sql_security: SqlSecurity,
    }

    /// The query of a view, and the columns that it gives the view.
    pub struct ViewBody {
        /// The query, whose output columns have the names of the view's.
        pub query: QueryStmt,
        /// The query's text as written.
        pub sql: String,
        pub column_definition_list: Vec<ColumnDefinition>,
    }

    /// A `CREATE VIEW` statement.
    pub struct CreateViewStmt {
        pub base: CreateViewBase,
        pub body: ViewBody,
    }

    /// A `CREATE MATERIALIZED VIEW` statement.
    pub struct CreateMaterializedViewStmt {
        pub base: CreateViewBase,
        pub source: MaterializedViewSource,
        pub partition_by_list: Vec<Expr>,
        pub cluster_by_list: Vec<Expr>,
    }

    /// Where a materialized view gets its rows.
    pub enum MaterializedViewSource {
        Query(ViewBody),
        /// `REPLICA OF`
        ReplicaOf(TableScan),
    }

    /// A `CREATE SNAPSHOT TABLE` statement.
    pub struct CreateSnapshotTableStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        /// The table the snapshot clones.
        pub clone_from: Box<TableScan>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// A `CREATE SCHEMA` statement.
    pub struct CreateSchemaStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        /// The `DEFAULT COLLATE` of the schema.
        pub collation_name: Option<Cow<'static, str>>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// A `CREATE FUNCTION` statement.
    pub struct CreateFunctionStmt {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        /// Whether the statement declares `RETURNS`.
        pub has_explicit_return_type: bool,
        pub signature: FunctionSignature,
        /// Whether this is `CREATE AGGREGATE FUNCTION`.
        pub is_aggregate: bool,
        /// `SQL` for a SQL body, `REMOTE` for a remote function, otherwise the written `LANGUAGE`,
        /// such as `js`.
        pub language: String,
        pub connection: Option<String>,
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
    pub struct CreateTableFunctionStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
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
        pub query: Option<QueryStmt>,
        pub sql_security: SqlSecurity,
    }

    /// A `CREATE PROCEDURE` statement.
    pub struct CreateProcedureStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        pub arguments: Vec<ProcedureSignatureArgument>,
        pub option_list: Vec<ResolvedOption>,
        pub definition: ProcedureDefinition,
    }

    /// What a procedure runs.
    pub enum ProcedureDefinition {
        /// The `BEGIN ... END` text of a procedure in SQL.
        Sql(String),
        /// A program for Apache Spark.
        Spark(SparkProgram),
    }

    /// The program of a procedure for Apache Spark, which its code holds or its options name.
    pub struct SparkProgram {
        /// Python, Java or Scala, in any case as written.
        pub language: String,
        /// The code after `AS`, which only a procedure in Python has; empty without one.
        pub code: String,
        /// The full name the catalog gives the connection.
        pub connection: String,
        pub external_security: SqlSecurity,
    }

    /// A `CREATE ROW ACCESS POLICY` statement.
    pub struct CreateRowAccessPolicyStmt {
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
    pub struct DropRowAccessPolicyStmt {
        pub is_if_exists: bool,
        /// `None` drops all policies.
        pub name: Option<String>,
        pub target_name_path: Vec<String>,
    }

    /// A `DROP` of any object without a statement of its own.
    pub struct DropStmt {
        pub object_kind: SchemaObjectKind,
        pub is_if_exists: bool,
        pub name_path: Vec<String>,
        pub drop_mode: DropMode,
        /// The parameter types that `DROP FUNCTION` lists to pick an overload.
        pub argument_types: Option<Vec<Type>>,
    }

    /// A `CREATE` of an object kind without a dedicated statement, such as a
    /// reservation.
    pub struct CreateEntityStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        /// The object kind as written.
        pub entity_type: String,
        /// The JSON or string that defines the object in place of options.
        pub body: Option<Value>,
        pub option_list: Vec<ResolvedOption>,
        /// When a data policy applies.
        pub condition: Option<Expr>,
    }

    /// An `ALTER` of an object kind without a dedicated statement.
    pub struct AlterEntityStmt {
        pub name_path: Vec<String>,
        pub alter_action_list: Vec<AlterAction>,
        /// The object kind as written.
        pub entity_type: String,
        pub is_if_exists: bool,
    }

    /// A `DROP` of an object kind without a dedicated statement.
    pub struct DropEntityStmt {
        /// The object kind as written.
        pub entity_type: String,
        pub is_if_exists: bool,
        pub name_path: Vec<String>,
    }

    /// A `CREATE SEARCH INDEX`, `CREATE VECTOR INDEX` or `CREATE AI INDEX` statement.
    pub struct CreateIndexStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        pub table_name_path: Vec<String>,
        pub table_scan: TableScan,
        pub index_type: IndexType,
        /// Whether the index covers `ALL COLUMNS`, those of `index_item_list` with options.
        pub index_all_columns: bool,
        /// Whether an AI index covers `AUTO COLUMNS`, which are those of type `STRING`.
        pub index_auto_columns: bool,
        pub index_item_list: Vec<IndexItem>,
        /// The `STORING(...)` columns.
        pub storing_expression_list: Vec<Expr>,
        pub partition_by_list: Vec<Expr>,
        pub connection: Option<String>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// One indexed column of a [`CreateIndexStmt`].
    pub struct IndexItem {
        pub column_ref: Expr,
        pub option_list: Vec<ResolvedOption>,
    }

    /// An `ALTER SEARCH INDEX` or `ALTER VECTOR INDEX` statement.
    pub struct AlterIndexStmt {
        pub name_path: Vec<String>,
        pub table_name_path: Vec<String>,
        pub index_type: IndexType,
        pub table_scan: TableScan,
        pub alter_action_list: Vec<AlterAction>,
        pub is_if_exists: bool,
    }

    /// A `DROP SEARCH INDEX`, `DROP VECTOR INDEX` or `DROP AI INDEX` statement.
    pub struct DropIndexStmt {
        pub is_if_exists: bool,
        pub name: String,
        pub table_name_path: Vec<String>,
        pub index_type: IndexType,
    }

    /// A `CREATE CONNECTION` statement.
    pub struct CreateConnectionStmt {
        pub name_path: Vec<String>,
        pub create_mode: CreateMode,
        pub option_list: Vec<ResolvedOption>,
    }

    /// A `CREATE EXTERNAL SCHEMA` statement.
    pub struct CreateExternalSchemaStmt {
        pub name_path: Vec<String>,
        pub is_temp: bool,
        pub create_mode: CreateMode,
        pub connection: Option<String>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// An `UNDROP SCHEMA` statement.
    pub struct UndropStmt {
        pub name_path: Vec<String>,
        pub is_if_not_exists: bool,
        pub for_system_time_expr: Option<Expr>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// An `ALTER` of a table, view, materialized view, schema, external schema,
    /// connection or model.
    pub struct AlterObjectStmt {
        pub object: AlterObject,
        pub name_path: Vec<String>,
        /// The table, if the expression of a column that is added reads its columns.
        pub table_scan: Option<Box<TableScan>>,
        pub alter_action_list: Vec<AlterAction>,
        pub is_if_exists: bool,
    }

    /// One action of an `ALTER` statement.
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
            collation_name: Option<Cow<'static, str>>,
        },
        /// `SET AS` of a BI capacity, to a JSON or a string.
        SetAs {
            body: Value,
        },
        /// `SET CONDITION` of a data policy.
        SetCondition {
            condition: Expr,
        },
        AlterColumn(Box<AlterColumnAction>),
        /// `REBUILD` of an index.
        Rebuild,
        /// `ADD REPLICA` of a schema.
        AddReplica {
            is_if_not_exists: bool,
            name: String,
            option_list: Vec<ResolvedOption>,
        },
        /// `DROP REPLICA` of a schema.
        DropReplica {
            is_if_exists: bool,
            name: String,
        },
    }

    /// `ADD COLUMN`.
    pub struct AddColumnAction {
        pub is_if_not_exists: bool,
        pub column_definition: ColumnDefinition,
    }

    /// `ALTER COLUMN`.
    pub struct AlterColumnAction {
        pub is_if_exists: bool,
        pub column: String,
        pub change: ColumnChange,
    }

    /// What an `ALTER COLUMN` changes.
    pub enum ColumnChange {
        SetOptions {
            option_list: Vec<ResolvedOption>,
        },
        SetDataType {
            /// The column of the table; `None` when `IF EXISTS` names a missing one.
            existing: Option<Column>,
            updated: Box<ColumnDefinition>,
        },
        SetDefault {
            /// Those of the table's column of exactly this name, for which alone BigQuery checks
            /// how long the value is.
            type_parameters: TypeParameterTree,
            default_value: ColumnDefaultValue,
        },
        SetGenerated {
            identity: IdentityColumn,
        },
        DropDefault,
        DropGenerated,
        DropNotNull,
    }

    /// `ADD PRIMARY KEY` or `ADD CONSTRAINT ... FOREIGN KEY`.
    pub struct AddConstraintAction {
        pub is_if_not_exists: bool,
        pub constraint: Constraint,
        /// The altered table, when the catalog has it.
        pub table: Option<Arc<dyn Table>>,
    }

    /// A table constraint.
    pub enum Constraint {
        PrimaryKey(PrimaryKey),
        ForeignKey(ForeignKey),
    }

    /// The signature of a user-defined function, as `CREATE FUNCTION` declares it.
    pub struct FunctionSignature {
        pub arguments: Vec<FunctionSignatureArgument>,
        /// The type a call returns; `None` for that of the body each call analyzes, when an
        /// argument is `ANY TYPE` and the declaration has no `RETURNS`.
        pub result: Option<Type>,
    }

    /// One parameter of a user-defined function.
    pub struct FunctionSignatureArgument {
        /// Empty if the parameter has none, which `CREATE FUNCTION` does not allow.
        pub name: String,
        /// `None` for `ANY TYPE`.
        pub ty: Option<Type>,
        /// Whether an aggregate function's parameter was declared `NOT AGGREGATE`, so a call
        /// passes it a constant rather than a per-row value.
        pub is_not_aggregate: bool,
    }

    /// One parameter of a procedure signature.
    pub struct ProcedureSignatureArgument {
        pub name: String,
        pub mode: ProcedureParameterMode,
        /// `None` for `ANY TYPE`.
        pub ty: Option<Type>,
    }

}

labelled_enum! {
    /// `CREATE`, `CREATE OR REPLACE` or `CREATE ... IF NOT EXISTS`.
    #[derive(Default)]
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
    /// How a routine's body may use an argument: per row (`SCALAR`), aggregated
    /// across rows (`AGGREGATE`), or constant across a group (`NOT_AGGREGATE`).
    #[derive(Default)]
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
    /// The kind of an index statement.
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum IndexType {
        Search => "SEARCH",
        Vector => "VECTOR",
        Ai => "AI",
    }
    pub fn label(self) -> &'static str;
}

impl CreateTableStmt {
    /// The table that `CLONE` or `COPY` names.
    pub fn copied_table(&self) -> Option<&TableScan> {
        match &self.source {
            Some(CreateTableSource::Clone(table) | CreateTableSource::Copy(table)) => Some(table),
            _ => None,
        }
    }

    /// The query of `AS SELECT`.
    pub fn query(&self) -> Option<&QueryStmt> {
        match &self.source {
            Some(CreateTableSource::Query(query)) => Some(query),
            _ => None,
        }
    }
}

impl CreateMaterializedViewStmt {
    /// The query and the columns, unless the view is a replica.
    pub fn body(&self) -> Option<&ViewBody> {
        match &self.source {
            MaterializedViewSource::Query(body) => Some(body),
            MaterializedViewSource::ReplicaOf(_) => None,
        }
    }

    /// The columns that the query gives the view; none for a replica.
    pub(crate) fn columns(&self) -> &[ColumnDefinition] {
        self.body()
            .map_or_default(|body| &body.column_definition_list[..])
    }
}

impl ColumnDefinition {
    /// A definition that says nothing but the name and the type of `column`.
    pub(crate) fn plain(name: String, column: ResolvedColumn) -> Self {
        ColumnDefinition {
            name,
            ty: column.ty.clone(),
            annotations: None,
            column,
            default_value: None,
            identity: None,
            generated: None,
            is_hidden: false,
            generation_error: None,
        }
    }

    /// The type parameters of the column and of the types nested in it.
    pub fn type_parameter_tree(&self) -> TypeParameterTree {
        ColumnAnnotations::type_parameter_tree(self.annotations.as_ref(), &self.ty)
    }

    /// The collation that the definition writes, which a default collation does not count to.
    pub fn collation(&self) -> Collation {
        ColumnAnnotations::collation(self.annotations.as_ref(), &self.ty)
    }
}

impl ColumnAnnotations {
    /// The type parameters in the annotations of a column of type `ty`.
    pub(crate) fn type_parameter_tree(annotations: Option<&Self>, ty: &Type) -> TypeParameterTree {
        let child = |index| annotations.and_then(|annotations| annotations.child_list.get(index));
        let children = match ty {
            Type::Struct(fields) => fields
                .iter()
                .enumerate()
                .map(|(index, field)| Self::type_parameter_tree(child(index), &field.ty))
                .collect(),
            Type::Array(element) => vec![Self::type_parameter_tree(child(0), element)],
            _ => Vec::new(),
        };
        TypeParameterTree {
            parameters: annotations.map_or_default(|annotations| annotations.type_parameters),
            children,
        }
    }

    /// The collation in the annotations of a column of type `ty`.
    fn collation(annotations: Option<&Self>, ty: &Type) -> Collation {
        let Some(annotations) = annotations else {
            return Collation::Unspecified;
        };
        if let Some(name) = &annotations.collation_name {
            return Collation::named(name);
        }
        let child = |index, ty| Self::collation(annotations.child_list.get(index), ty);
        match ty {
            Type::Array(element) => Collation::nested([child(0, element)]),
            Type::Struct(fields) => {
                let fields = fields.iter().enumerate();
                Collation::nested(fields.map(|(index, field)| child(index, &field.ty)))
            }
            _ => Collation::Unspecified,
        }
    }
}

impl AlterAction {
    /// The action in SQL, such as `ADD COLUMN`.
    pub fn sql(&self) -> &'static str {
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
            AlterAction::SetAs { .. } => "SET AS",
            AlterAction::SetCondition { .. } => "SET CONDITION",
            AlterAction::AlterColumn(alter) => match alter.change {
                ColumnChange::SetOptions { .. } => "ALTER COLUMN SET OPTIONS",
                ColumnChange::SetDataType { .. } => "ALTER COLUMN SET DATA TYPE",
                ColumnChange::SetDefault { .. } => "ALTER COLUMN SET DEFAULT",
                ColumnChange::SetGenerated { .. } => "ALTER COLUMN SET GENERATED",
                ColumnChange::DropDefault => "ALTER COLUMN DROP DEFAULT",
                ColumnChange::DropGenerated => "ALTER COLUMN DROP GENERATED",
                ColumnChange::DropNotNull => "ALTER COLUMN DROP NOT NULL",
            },
            AlterAction::Rebuild => "REBUILD",
            AlterAction::AddReplica { .. } => "ADD REPLICA",
            AlterAction::DropReplica { .. } => "DROP REPLICA",
        }
    }
}
