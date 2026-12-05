use super::*;
use crate::labelled_enum::labelled_enum;
use crate::types::Type;
use std::sync::Arc;

macro_rules! statements_carrying_a_hint_list {
    (
        $(#[$meta:meta])*
        pub enum Statement {
            $($variant:ident($stmt:ident),)+
        }
    ) => {
        $(#[$meta])*
        pub enum Statement {
            $($variant($stmt),)+
        }

        impl Statement {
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

            pub(super) fn dump_body(
                &self,
                out: &mut dyn std::fmt::Write,
                depth: usize,
            ) -> std::fmt::Result {
                match self {
                    $(Statement::$variant(s) => s.dump(out, depth),)+
                }
            }
        }
    };
}

statements_carrying_a_hint_list! {
    #[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct QueryStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub output_columns: Vec<OutputColumn>,
    pub is_value_table: bool,
    pub query: Scan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputColumn {
    pub name: Arc<str>,
    pub column: ResolvedColumn,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ObjectAccess {
        None => "NONE",
        Read => "READ",
        Write => "WRITE",
        ReadWrite => "READ_WRITE",
    }
    pub fn label(self) -> &'static str;
}

impl ObjectAccess {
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

#[derive(Debug, Clone, PartialEq)]
pub struct AssertRowsModified {
    pub rows: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DmlValue {
    Value(Expr),
    Default(Type),
}

#[derive(Debug, Clone, PartialEq)]
pub struct InsertRow {
    pub value_list: Vec<DmlValue>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum InsertMode {
        OrError => "OR ERROR",
        OrIgnore => "OR IGNORE",
        OrReplace => "OR REPLACE",
        OrUpdate => "OR UPDATE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct InsertStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub table_scan: TableScan,
    pub insert_mode: InsertMode,
    pub assert_rows_modified: Option<AssertRowsModified>,
    pub insert_column_list: Vec<ResolvedColumn>,
    pub source: InsertSource,
    pub column_access_list: Vec<ObjectAccess>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InsertSource {
    Query {
        query: Scan,
        output_column_list: Vec<ResolvedColumn>,
    },
    Rows(Vec<InsertRow>),
}

impl InsertSource {
    pub fn query(&self) -> Option<&Scan> {
        match self {
            InsertSource::Query { query, .. } => Some(query),
            InsertSource::Rows(_) => None,
        }
    }

    pub fn output_column_list(&self) -> &[ResolvedColumn] {
        match self {
            InsertSource::Query {
                output_column_list, ..
            } => output_column_list,
            InsertSource::Rows(_) => &[],
        }
    }

    pub fn row_list(&self) -> &[InsertRow] {
        match self {
            InsertSource::Query { .. } => &[],
            InsertSource::Rows(row_list) => row_list,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeleteStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub table_scan: TableScan,
    pub assert_rows_modified: Option<AssertRowsModified>,
    pub column_access_list: Vec<ObjectAccess>,
    pub where_expr: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub table_scan: TableScan,
    pub column_access_list: Vec<ObjectAccess>,
    pub assert_rows_modified: Option<AssertRowsModified>,
    pub where_expr: Expr,
    pub update_item_list: Vec<UpdateItem>,
    pub from_scan: Option<Scan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TruncateStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub table_scan: TableScan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub table_scan: TableScan,
    pub column_access_list: Vec<ObjectAccess>,
    pub from_scan: Scan,
    pub merge_expr: Expr,
    pub when_clause_list: Vec<MergeWhen>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeWhen {
    pub match_type: MergeMatchType,
    pub match_expr: Option<Expr>,
    pub action_type: MergeActionType,
    pub insert_column_list: Vec<ResolvedColumn>,
    pub insert_row: Option<InsertRow>,
    pub update_item_list: Vec<UpdateItem>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MergeMatchType {
        Matched => "MATCHED",
        NotMatchedBySource => "NOT_MATCHED_BY_SOURCE",
        NotMatchedByTarget => "NOT_MATCHED_BY_TARGET",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MergeActionType {
        Insert => "INSERT",
        Update => "UPDATE",
        Delete => "DELETE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateItem {
    pub target: Expr,
    pub set_value: DmlValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignmentOp {
    DefaultAssign,
    AddAssign,
    SubAssign,
}

impl AssignmentOp {
    pub fn compound_label(self) -> Option<&'static str> {
        match self {
            AssignmentOp::DefaultAssign => None,
            AssignmentOp::AddAssign => Some("+="),
            AssignmentOp::SubAssign => Some("-="),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedOption {
    pub qualifier: Option<String>,
    pub name: String,
    pub value: Expr,
    pub assignment_op: AssignmentOp,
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

#[derive(Debug, Clone, PartialEq)]
pub struct CallArgument {
    pub expr: Expr,
    pub mode: ProcedureArgumentMode,
    pub variable: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub system_procedure: Option<super::SystemProcedure>,
    pub procedure_name_path: Vec<String>,
    pub signature: ProcedureSignature,
    pub argument_list: Vec<CallArgument>,
}

macro_rules! dcl_statement_structs {
    ($($stmt:ident),+ $(,)?) => {$(
        #[derive(Debug, Clone, PartialEq)]
        pub struct $stmt {
            pub hint_list: Vec<ResolvedOption>,
            pub privilege_list: Vec<Privilege>,
            pub object_type_list: Vec<String>,
            pub name_path: Vec<String>,
            pub grantee_expr_list: Vec<Expr>,
        }
    )+};
}

dcl_statement_structs!(GrantStmt, RevokeStmt);

#[derive(Debug, Clone, PartialEq)]
pub struct Privilege {
    pub action_type: String,
    pub unit_list: Vec<ObjectUnit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectUnit {
    pub name_path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportDataStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub option_list: Vec<ResolvedOption>,
    pub output_column_list: Vec<OutputColumn>,
    pub is_value_table: bool,
    pub query: Scan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportModelStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub model_name_path: Vec<String>,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadDataStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub insertion_mode: LoadInsertionMode,
    pub base: CreateTableBase,
    pub partition_by_list: Vec<Expr>,
    pub cluster_by_list: Vec<Expr>,
    pub from_files_option_list: Vec<ResolvedOption>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LoadInsertionMode {
        Into => "INTO",
        Overwrite => "OVERWRITE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssertStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub expression: Expr,
    pub description: String,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum TransactionReadWriteMode {
        #[default]
        ModeUnspecified => "MODE_UNSPECIFIED",
        ModeReadOnly => "MODE_READ_ONLY",
        ModeReadWrite => "MODE_READ_WRITE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct BeginStmt {
    pub hint_list: Vec<ResolvedOption>,
    pub read_write_mode: TransactionReadWriteMode,
    pub isolation_level_list: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommitStmt {
    pub hint_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RollbackStmt {
    pub hint_list: Vec<ResolvedOption>,
}
