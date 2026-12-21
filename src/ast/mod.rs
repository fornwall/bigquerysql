//! Syntax trees: the output of parsing, before names and types are resolved.
//!
//! [`parse`](crate::parse) turns one statement into a [`Statement`] whose
//! [`kind`](Statement::kind) holds the statement's node, such as a
//! [`QueryStatement`]. [`parse_expression`](crate::parse_expression),
//! [`parse_type`](crate::parse_type) and [`parse_script`](crate::parse_script)
//! produce an [`Expr`], a [`Type`] and a [`Script`]. Parsing needs no catalog
//! and accepts SQL that analysis may still reject.
//!
//! Every node records the [`Span`](crate::Span) of source bytes it was parsed from, so a
//! tool can point back into the original SQL. Node names follow
//! GoogleSQL's parse tree without its `AST` prefix: its `ASTQueryStatement` is
//! [`QueryStatement`] here. [`visit`] walks any tree generically, and
//! [`Visitable::debug_string`](visit::Visitable::debug_string) prints one.
//!
//! ```
//! use bigquerysql::ast::visit::{Node, Visitable as _};
//! use bigquerysql::parse;
//!
//! let sql = "SELECT a, b FROM dataset.t WHERE a > 1";
//! let statement = parse(sql)?;
//! let tables: Vec<&str> = statement
//!     .descendants()
//!     .filter_map(Node::as_table_path)
//!     .map(|path| path.span.text(sql))
//!     .collect();
//! assert_eq!(tables, ["dataset.t"]);
//! # Ok::<(), bigquerysql::Error>(())
//! ```

mod alter;
mod analyze;
mod assign;
mod batch;
mod block;
pub(crate) mod catalog_paths;
mod column;
mod constant;
mod create;
mod ddl;
mod dml;
mod drop;
mod dump;
mod entity;
mod explain;
mod export;
mod expr;
mod from;
mod function;
mod grant;
mod graph;
mod group_by;
mod hint;
mod index;
mod introspect;
mod load;
mod match_recognize;
mod merge;
mod model;
mod modules;
mod name;
mod node;
mod options;
mod pipe;
mod policy;
mod property_graph;
mod query;
mod rename;
mod schema;
mod script;
mod select;
mod table_op;
mod tvf;
mod txn;
mod ty;
pub(crate) mod unparse;
mod view;
pub mod visit;
mod window;

pub use crate::spine::Spine;
pub use alter::*;
pub use analyze::*;
pub use assign::*;
pub use batch::*;
pub use block::*;
pub use column::*;
pub use constant::*;
pub use create::*;
pub use ddl::*;
pub use dml::*;
pub use drop::*;
pub use entity::*;
pub use explain::*;
pub use export::*;
pub use expr::*;
pub use from::*;
pub use function::*;
pub use grant::*;
pub use graph::*;
pub use group_by::*;
pub use hint::*;
pub use index::*;
pub use introspect::*;
pub use load::*;
pub use match_recognize::*;
pub use merge::*;
pub use model::*;
pub use modules::*;
pub use name::*;
pub use options::*;
pub use pipe::*;
pub use policy::*;
pub use property_graph::*;
pub use query::*;
pub use rename::*;
pub use schema::*;
pub use script::*;
pub use select::*;
pub use table_op::*;
pub use tvf::*;
pub use txn::*;
pub use ty::*;
pub use view::*;
pub use window::*;

use node::node;

node! {
    /// One parsed SQL statement.
    Statement { kind: StatementKind } as "",
}

macro_rules! statement_kinds {
    ($($variant:ident: $node:ident => $name:literal,)+) => {
        node! {
            /// The kinds of statement, each wrapping its syntax node.
            kind StatementKind {
                $(#[doc = concat!("`", $name, "`.")] $variant(Box<$node>) as $name,)+
            },
        }

        $(
            impl From<$node> for Statement {
                fn from(node: $node) -> Self {
                    Statement {
                        span: node.span,
                        kind: StatementKind::$variant(Box::new(node)),
                    }
                }
            }
        )+
    };
}

impl StatementKind {
    /// The statement's leading keywords, such as `CREATE TABLE`; a hinted statement reports
    /// those of the statement it hints.
    pub fn name(&self) -> &'static str {
        match self {
            StatementKind::Hinted(hinted) => hinted.statement.kind.name(),
            kind => node::Kind::name(kind),
        }
    }
}

impl Statement {
    /// The statement without its leading `@{...}` hint, if it has one.
    pub(crate) fn unhinted(&self) -> &Statement {
        match &self.kind {
            StatementKind::Hinted(hinted) => &hinted.statement,
            _ => self,
        }
    }
}

statement_kinds! {
    Hinted: HintedStatement => "@{}",
    Query: QueryStatement => "SELECT",
    Subpipeline: SubpipelineStatement => "|>",
    CreateTable: CreateTableStatement => "CREATE TABLE",
    CreateExternalTable: CreateExternalTableStatement => "CREATE EXTERNAL TABLE",
    CreateLiveTable: CreateLiveTableStatement => "CREATE LIVE TABLE",
    CreateSnapshotTable: CreateSnapshotTableStatement => "CREATE SNAPSHOT TABLE",
    CreateSnapshot: CreateSnapshotStatement => "CREATE SNAPSHOT SCHEMA",
    CreateFunction: CreateFunctionStatement => "CREATE FUNCTION",
    CreateTableFunction: CreateTableFunctionStatement => "CREATE TABLE FUNCTION",
    CreateProcedure: CreateProcedureStatement => "CREATE PROCEDURE",
    CreateView: CreateViewStatement => "CREATE VIEW",
    CreateIndex: CreateIndexStatement => "CREATE INDEX",
    CreateModel: CreateModelStatement => "CREATE MODEL",
    CreateSchema: CreateSchemaStatement => "CREATE SCHEMA",
    CreateExternalSchema: CreateExternalSchemaStatement => "CREATE EXTERNAL SCHEMA",
    CreateDatabase: CreateDatabaseStatement => "CREATE DATABASE",
    CreateConnection: CreateConnectionStatement => "CREATE CONNECTION",
    CreateSequence: CreateSequenceStatement => "CREATE SEQUENCE",
    CreateConstant: CreateConstantStatement => "CREATE CONSTANT",
    CreatePropertyGraph: CreatePropertyGraphStatement => "CREATE PROPERTY GRAPH",
    CreatePropertyGraphType: CreatePropertyGraphTypeStatement => "CREATE PROPERTY GRAPH TYPE",
    CreateRowAccessPolicy: CreateRowAccessPolicyStatement => "CREATE ROW ACCESS POLICY",
    CreatePrivilegeRestriction: CreatePrivilegeRestrictionStatement => "CREATE PRIVILEGE RESTRICTION",
    CreateEntity: CreateEntityStatement => "CREATE",
    Drop: DropStatement => "DROP",
    DropObject: DropObjectStatement => "DROP",
    DropRowAccessPolicy: DropRowAccessPolicyStatement => "DROP ROW ACCESS POLICY",
    DropAllRowAccessPolicies: DropAllRowAccessPoliciesStatement => "DROP ALL ROW ACCESS POLICIES",
    Undrop: UndropStatement => "UNDROP",
    DropPrivilegeRestriction: DropPrivilegeRestrictionStatement => "DROP",
    Grant: GrantStatement => "GRANT",
    Revoke: RevokeStatement => "REVOKE",
    DropEntity: DropEntityStatement => "DROP",
    Alter: AlterStatement => "ALTER",
    AlterIndex: AlterIndexStatement => "ALTER",
    AlterEntity: AlterEntityStatement => "ALTER",
    AlterRowAccessPolicy: AlterRowAccessPolicyStatement => "ALTER ROW ACCESS POLICY",
    AlterPrivilegeRestriction: AlterPrivilegeRestrictionStatement => "ALTER PRIVILEGE RESTRICTION",
    AlterAllRowAccessPolicies: AlterAllRowAccessPoliciesStatement => "ALTER ALL ROW ACCESS POLICIES",
    Insert: InsertStatement => "INSERT",
    Delete: DeleteStatement => "DELETE",
    Update: UpdateStatement => "UPDATE",
    Truncate: TruncateStatement => "TRUNCATE TABLE",
    Merge: MergeStatement => "MERGE",
    Begin: BeginStatement => "BEGIN TRANSACTION",
    StartBatch: StartBatchStatement => "START BATCH",
    RunBatch: RunBatchStatement => "RUN BATCH",
    AbortBatch: AbortBatchStatement => "ABORT BATCH",
    SetTransaction: SetTransactionStatement => "SET TRANSACTION",
    SingleAssignment: SingleAssignment => "SET",
    ParameterAssignment: ParameterAssignment => "SET",
    SystemVariableAssignment: SystemVariableAssignment => "SET",
    AssignmentFromStruct: AssignmentFromStruct => "SET",
    Commit: CommitStatement => "COMMIT",
    Rollback: RollbackStatement => "ROLLBACK",
    Assert: AssertStatement => "ASSERT",
    Call: CallStatement => "CALL",
    ExecuteImmediate: ExecuteImmediateStatement => "EXECUTE IMMEDIATE",
    Import: ImportStatement => "IMPORT",
    Module: ModuleStatement => "MODULE",
    ExportData: ExportDataStatement => "EXPORT DATA",
    ExportModel: ExportModelStatement => "EXPORT MODEL",
    ExportMetadata: ExportMetadataStatement => "EXPORT TABLE METADATA",
    Describe: DescribeStatement => "DESCRIBE",
    Show: ShowStatement => "SHOW",
    Rename: RenameStatement => "RENAME",
    DefineTable: DefineTableStatement => "DEFINE TABLE",
    Analyze: AnalyzeStatement => "ANALYZE",
    Explain: ExplainStatement => "EXPLAIN",
    CloneData: CloneDataStatement => "CLONE DATA",
    LoadData: AuxLoadDataStatement => "LOAD DATA",
    BeginEndBlock: BeginEndBlock => "BEGIN",
    If: IfStatement => "IF",
    Case: CaseStatement => "CASE",
    While: WhileStatement => "WHILE",
    Repeat: RepeatStatement => "REPEAT",
    ForIn: ForInStatement => "FOR IN",
    VariableDeclaration: VariableDeclaration => "DECLARE",
    Break: BreakStatement => "BREAK",
    Continue: ContinueStatement => "CONTINUE",
    Return: ReturnStatement => "RETURN",
    Raise: RaiseStatement => "RAISE",
}
