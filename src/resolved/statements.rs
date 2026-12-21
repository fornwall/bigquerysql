use super::*;
use crate::labelled_enum::labelled_enum;
use crate::types::Type;
use std::sync::Arc;

tree_types! {
    /// A query statement.
    pub struct QueryStmt {
        pub hint_list: Vec<ResolvedOption>,
        /// The result columns, in order, with their output names.
        pub output_columns: Vec<OutputColumn>,
        /// Whether the result is a value table, as `SELECT AS STRUCT` and
        /// `SELECT AS VALUE` produce: one unnamed column whose values are the rows.
        pub is_value_table: bool,
        pub query: Scan,
    }

    /// A named result column of a statement or query body.
    pub struct OutputColumn {
        /// The output name; anonymous columns get an internal name starting with `$`.
        pub name: Arc<str>,
        pub column: ResolvedColumn as read,
    }

    /// The `ASSERT_ROWS_MODIFIED` clause of a DML statement.
    pub struct AssertRowsModified {
        pub rows: Expr,
    }

    /// A value a DML statement writes to a column.
    pub enum DmlValue {
        Value(Expr),
        /// The `DEFAULT` keyword, for a column of this type.
        Default(Type),
    }

    /// One row of an `INSERT ... VALUES` list.
    pub struct InsertRow {
        pub value_list: Vec<DmlValue>,
    }

    /// An `INSERT` statement.
    pub struct InsertStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub table_scan: TableScan,
        pub insert_mode: InsertMode,
        pub assert_rows_modified: Option<AssertRowsModified>,
        /// The target columns, in the order the source supplies their values.
        pub insert_column_list: Vec<ResolvedColumn> as read,
        pub source: InsertSource,
        /// The access to each column of `table_scan.column_list`.
        pub column_access_list: Vec<ObjectAccess>,
    }

    /// Where an `INSERT` gets its rows.
    pub enum InsertSource {
        /// A query; `output_column_list` lists its columns in `insert_column_list` order.
        Query {
            query: Scan,
            output_column_list: Vec<ResolvedColumn> as read,
        },
        /// A `VALUES` list.
        Rows(Vec<InsertRow>),
    }

    /// A `DELETE` statement.
    pub struct DeleteStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub table_scan: TableScan,
        pub assert_rows_modified: Option<AssertRowsModified>,
        /// The access to each column of `table_scan.column_list`.
        pub column_access_list: Vec<ObjectAccess>,
        pub where_expr: Expr,
    }

    /// An `UPDATE` statement.
    pub struct UpdateStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub table_scan: TableScan,
        /// The access to each column of `table_scan.column_list`.
        pub column_access_list: Vec<ObjectAccess>,
        pub assert_rows_modified: Option<AssertRowsModified>,
        pub where_expr: Expr,
        pub update_item_list: Vec<UpdateItem>,
        /// The `FROM` clause joined with the target table.
        pub from_scan: Option<Scan>,
    }

    /// A `TRUNCATE TABLE` statement.
    pub struct TruncateStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub table_scan: TableScan,
    }

    /// A `MERGE` statement.
    pub struct MergeStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub table_scan: TableScan,
        /// The access to each column of `table_scan.column_list`.
        pub column_access_list: Vec<ObjectAccess>,
        /// The `USING` source.
        pub from_scan: Scan,
        /// The `ON` condition.
        pub merge_expr: Expr,
        pub when_clause_list: Vec<MergeWhen>,
    }

    /// A `WHEN ... THEN` clause of a `MERGE`.
    pub struct MergeWhen {
        pub match_type: MergeMatchType,
        /// The clause's `AND` condition.
        pub match_expr: Option<Expr>,
        pub action_type: MergeActionType,
        pub insert_column_list: Vec<ResolvedColumn> as read,
        pub insert_row: Option<InsertRow>,
        pub update_item_list: Vec<UpdateItem>,
    }

    /// One `SET target = value` of an `UPDATE` or `MERGE`.
    pub struct UpdateItem {
        /// The column, or a field path within it, being set.
        pub target: Expr,
        pub set_value: DmlValue,
    }

    /// One entry of an `OPTIONS(...)` list or a hint.
    pub struct ResolvedOption {
        /// The hint qualifier, as `q` in `@{q.name = value}`.
        pub qualifier: Option<String>,
        pub name: String,
        /// The value; an evaluated option holds a literal.
        pub value: Expr,
        pub assignment_op: AssignmentOp,
    }

    /// One argument of a `CALL`.
    pub struct CallArgument {
        pub expr: Expr,
        pub mode: ProcedureArgumentMode,
        /// The script variable the argument names, which an `OUT` or `INOUT`
        /// argument writes back to.
        pub variable: Option<String>,
    }

    /// A `CALL` of a stored or system procedure.
    pub struct CallStmt {
        pub hint_list: Vec<ResolvedOption>,
        /// The system procedure called, such as `BQ.ABORT_SESSION`; `None` for a
        /// catalog procedure.
        pub system_procedure: Option<super::SystemProcedure>,
        pub procedure_name_path: Vec<String>,
        pub signature: ProcedureSignature,
        pub argument_list: Vec<CallArgument>,
    }

    /// A `GRANT` statement.
    pub struct GrantStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub privilege_list: Vec<Privilege>,
        /// The object type as written, such as `["TABLE"]`.
        pub object_type_list: Vec<String>,
        pub name_path: Vec<String>,
        /// The principals, as string expressions.
        pub grantee_expr_list: Vec<Expr>,
    }

    /// A `REVOKE` statement.
    pub struct RevokeStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub privilege_list: Vec<Privilege>,
        /// The object type as written, such as `["TABLE"]`.
        pub object_type_list: Vec<String>,
        pub name_path: Vec<String>,
        /// The principals, as string expressions.
        pub grantee_expr_list: Vec<Expr>,
    }

    /// A role or privilege a `GRANT` or `REVOKE` names.
    pub struct Privilege {
        pub action_type: String,
        pub unit_list: Vec<ObjectUnit>,
    }

    /// A column or field path a privilege is restricted to.
    pub struct ObjectUnit {
        pub name_path: Vec<String>,
    }

    /// An `EXPORT DATA` statement.
    pub struct ExportDataStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub option_list: Vec<ResolvedOption>,
        pub output_column_list: Vec<OutputColumn>,
        pub is_value_table: bool,
        pub query: Scan,
    }

    /// An `EXPORT MODEL` statement.
    pub struct ExportModelStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub model_name_path: Vec<String>,
        pub option_list: Vec<ResolvedOption>,
    }

    /// A `LOAD DATA` statement; `base` describes the target table.
    pub struct LoadDataStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub insertion_mode: LoadInsertionMode,
        pub base: CreateTableBase,
        pub partition_by_list: Vec<Expr>,
        pub cluster_by_list: Vec<Expr>,
        /// The `FROM FILES(...)` options.
        pub from_files_option_list: Vec<ResolvedOption>,
    }

    /// An `ASSERT` statement.
    pub struct AssertStmt {
        pub hint_list: Vec<ResolvedOption>,
        pub expression: Expr,
        /// The `AS` description; empty when absent.
        pub description: String,
    }

    /// A `BEGIN [TRANSACTION]` statement.
    pub struct BeginStmt {
        pub hint_list: Vec<ResolvedOption>,
    }

    /// A `COMMIT [TRANSACTION]` statement.
    pub struct CommitStmt {
        pub hint_list: Vec<ResolvedOption>,
    }

    /// A `ROLLBACK [TRANSACTION]` statement.
    pub struct RollbackStmt {
        pub hint_list: Vec<ResolvedOption>,
    }
}

macro_rules! statements_carrying_a_hint_list {
    (
        $(#[$meta:meta])*
        pub enum Statement {
            $($variant:ident($stmt:ident),)+
        }
    ) => {
        tree_types! {
            $(#[$meta])*
            pub enum Statement {
                $($variant($stmt),)+
            }
        }

        impl Statement {
            /// The statement-level hints, written `@{...}` before the statement.
            pub fn hint_list(&self) -> &[ResolvedOption] {
                match self {
                    $(Statement::$variant(s) => &s.hint_list,)+
                }
            }

            pub(crate) fn set_hint_list(&mut self, hints: Vec<ResolvedOption>) {
                let slot = match self {
                    $(Statement::$variant(s) => &mut s.hint_list,)+
                };
                *slot = hints;
            }

            /// GoogleSQL's name of the statement's node, such as `QueryStmt`.
            pub(super) fn node_name(&self) -> &'static str {
                if let Statement::AlterObject(alter) = self {
                    return alter.object.node_name();
                }
                match self {
                    $(Statement::$variant(_) => stringify!($stmt),)+
                }
            }
        }
    };
}

statements_carrying_a_hint_list! {
    /// A resolved statement, the root of a resolved tree.
    pub enum Statement {
        Query(QueryStmt),
        Insert(InsertStmt),
        Delete(DeleteStmt),
        Update(UpdateStmt),
        Merge(MergeStmt),
        Truncate(TruncateStmt),
        CreateTable(CreateTableStmt),
        CreateTableAsSelect(CreateTableAsSelectStmt),
        CreateExternalTable(CreateExternalTableStmt),
        CreateModel(CreateModelStmt),
        CreateView(CreateViewStmt),
        CreateMaterializedView(CreateMaterializedViewStmt),
        CreateSnapshotTable(CreateSnapshotTableStmt),
        CreateSchema(CreateSchemaStmt),
        CreateFunction(CreateFunctionStmt),
        CreateTableFunction(CreateTableFunctionStmt),
        CreateProcedure(CreateProcedureStmt),
        CreatePropertyGraph(CreatePropertyGraphStmt),
        CreateRowAccessPolicy(CreateRowAccessPolicyStmt),
        Drop(DropStmt),
        DropFunction(DropFunctionStmt),
        DropTableFunction(DropTableFunctionStmt),
        DropMaterializedView(DropMaterializedViewStmt),
        DropSnapshotTable(DropSnapshotTableStmt),
        DropRowAccessPolicy(DropRowAccessPolicyStmt),
        Grant(GrantStmt),
        Revoke(RevokeStmt),
        AlterObject(AlterObjectStmt),
        AlterTableSetOptions(AlterTableSetOptionsStmt),
        CreateEntity(CreateEntityStmt),
        AlterEntity(AlterEntityStmt),
        CreateIndex(CreateIndexStmt),
        AlterIndex(AlterIndexStmt),
        DropIndex(DropIndexStmt),
        ExportData(ExportDataStmt),
        ExportModel(ExportModelStmt),
        LoadData(LoadDataStmt),
        CreateConnection(CreateConnectionStmt),
        CreateExternalSchema(CreateExternalSchemaStmt),
        Undrop(UndropStmt),
        Assert(AssertStmt),
        Call(CallStmt),
        Begin(BeginStmt),
        Commit(CommitStmt),
        Rollback(RollbackStmt),
    }
}

labelled_enum! {
    /// How a DML statement uses one column of its target table.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum ObjectAccess {
        None => "NONE",
        Read => "READ",
        Write => "WRITE",
        ReadWrite => "READ_WRITE",
    }
    pub fn label(self) -> &'static str;
}

impl ObjectAccess {
    /// The access that covers both `self` and `other`.
    #[must_use]
    pub(crate) fn union_with(self, other: ObjectAccess) -> ObjectAccess {
        use ObjectAccess::{None, Read, ReadWrite, Write};
        match (self, other) {
            (None, a) | (a, None) => a,
            (Read, Read) => Read,
            (Write, Write) => Write,
            (Read | Write | ReadWrite, ReadWrite)
            | (ReadWrite, Read | Write)
            | (Read, Write)
            | (Write, Read) => ReadWrite,
        }
    }
}

labelled_enum! {
    /// An `INSERT OR ...` conflict mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum InsertMode {
        OrError => "OR ERROR",
        OrIgnore => "OR IGNORE",
        OrReplace => "OR REPLACE",
        OrUpdate => "OR UPDATE",
    }
    pub fn label(self) -> &'static str;
}

impl InsertSource {
    /// The source query, if the rows come from one.
    pub fn query(&self) -> Option<&Scan> {
        match self {
            InsertSource::Query { query, .. } => Some(query),
            InsertSource::Rows(_) => None,
        }
    }

    /// The source query's columns; empty for a `VALUES` list.
    pub fn output_column_list(&self) -> &[ResolvedColumn] {
        match self {
            InsertSource::Query {
                output_column_list, ..
            } => output_column_list,
            InsertSource::Rows(_) => &[],
        }
    }

    /// The `VALUES` rows; empty for a query source.
    pub fn row_list(&self) -> &[InsertRow] {
        match self {
            InsertSource::Query { .. } => &[],
            InsertSource::Rows(row_list) => row_list,
        }
    }
}

labelled_enum! {
    /// Which rows a `MERGE` `WHEN` clause applies to.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum MergeMatchType {
        Matched => "MATCHED",
        NotMatchedBySource => "NOT_MATCHED_BY_SOURCE",
        NotMatchedByTarget => "NOT_MATCHED_BY_TARGET",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// The action of a `MERGE` `WHEN` clause.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum MergeActionType {
        Insert => "INSERT",
        Update => "UPDATE",
        Delete => "DELETE",
    }
    pub fn label(self) -> &'static str;
}

/// How an option is assigned: `=`, `+=` or `-=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum AssignmentOp {
    DefaultAssign,
    AddAssign,
    SubAssign,
}

impl AssignmentOp {
    /// `+=` or `-=`; `None` for a plain `=`.
    pub fn compound_label(self) -> Option<&'static str> {
        match self {
            AssignmentOp::DefaultAssign => None,
            AssignmentOp::AddAssign => Some("+="),
            AssignmentOp::SubAssign => Some("-="),
        }
    }
}

impl ResolvedOption {
    pub(crate) fn set_evaluated_value(&mut self, value: Value) {
        self.value = Expr::Literal {
            value,
            ty: self.value.ty().clone(),
            has_explicit_type: true,
            float_literal_id: FloatLiteralId::default(),
        };
    }
}

labelled_enum! {
    /// `LOAD DATA INTO` (append) or `LOAD DATA OVERWRITE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum LoadInsertionMode {
        Into => "INTO",
        Overwrite => "OVERWRITE",
    }
    pub fn label(self) -> &'static str;
}
