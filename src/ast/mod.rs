//! Syntax trees: the output of parsing, before names and types are resolved.
//!
//! [`parse`](crate::parse) turns one statement into a [`Statement`] whose
//! [`kind`](Statement::kind) holds the statement's node, such as a
//! [`QueryStatement`]. [`parse_expression`](crate::parse_expression),
//! [`parse_type`](crate::parse_type) and [`parse_script`](crate::parse_script)
//! produce an [`Expr`], a [`Type`] and a [`Script`]. Parsing needs no catalog
//! and accepts SQL that analysis may still reject.
//!
//! Every node records the [`Span`] of source bytes it was parsed from, so a
//! tool can point back into the original SQL. Node names follow
//! GoogleSQL's parse tree without its `AST` prefix: its `ASTQueryStatement` is
//! [`QueryStatement`] here. [`visit`] walks any tree generically, and
//! [`Visitable::debug_string`](visit::Visitable::debug_string) prints one.
//!
//! ```
//! use bigquerysql::ast::visit::Visitable as _;
//! use bigquerysql::parse;
//!
//! let sql = "SELECT a, b FROM dataset.t WHERE a > 1";
//! let statement = parse(sql)?;
//! let tables = statement.as_node().catalog_paths();
//! assert_eq!(tables[0].span.text(sql), "dataset.t");
//! # Ok::<(), bigquerysql::Error>(())
//! ```

mod alter;
mod assign;
mod block;
pub(crate) mod catalog_paths;
mod column;
mod create;
mod ddl;
mod dml;
mod drop;
mod dump;
mod entity;
mod export;
mod expr;
mod from;
mod function;
mod grant;
mod graph;
mod group_by;
mod hint;
mod index;
mod load;
mod match_recognize;
mod merge;
mod model;
mod name;
pub(crate) mod node;
mod options;
mod pipe;
mod policy;
mod property_graph;
mod query;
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
pub use assign::*;
pub use block::*;
pub use column::*;
pub use create::*;
pub use ddl::*;
pub use dml::*;
pub use drop::*;
pub use entity::*;
pub use export::*;
pub use expr::*;
pub use from::*;
pub use function::*;
pub use grant::*;
pub use graph::*;
pub use group_by::*;
pub use hint::*;
pub use index::*;
pub use load::*;
pub use match_recognize::*;
pub use merge::*;
pub use model::*;
pub use name::*;
pub use options::*;
pub use pipe::*;
pub use policy::*;
pub use property_graph::*;
pub use query::*;
pub use schema::*;
pub use script::*;
pub use select::*;
pub use table_op::*;
pub use tvf::*;
pub use txn::*;
pub use ty::*;
pub use view::*;
pub use window::*;

use crate::error::Span;
use crate::labelled_enum::labelled_enum;
pub use node::Content;
use node::node;

node! {
    /// One parsed SQL statement.
    Statement { kind: StatementKind } as "",
    /// What GoogleSQL has and BigQuery refuses wherever it stands: a statement such as `EXPLAIN`,
    /// an expression such as a lambda, or a clause such as `ON CONFLICT`. Its syntax is checked. It
    /// keeps the `content` that BigQuery looks up tables in before it refuses it.
    NotSupported {
        /// GoogleSQL's name for the node, such as `"ExplainStatement"`.
        -name: &'static str,
        content: Content,
    } as *name,
}

macro_rules! statement_kinds {
    ($($variant:ident: $node:ident,)+) => {
        node! {
            /// The kinds of statement, each wrapping its syntax node.
            kind StatementKind {
                $($variant(Box<$node>),)+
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

impl Statement {
    /// The statement without its leading `@{...}` hint, if it has one.
    pub fn unhinted(&self) -> &Statement {
        match &self.kind {
            StatementKind::Hinted(hinted) => &hinted.statement,
            _ => self,
        }
    }
}

statement_kinds! {
    Hinted: HintedStatement,
    Query: QueryStatement,
    CreateTable: CreateTableStatement,
    CreateExternalTable: CreateExternalTableStatement,
    CreateSnapshotTable: CreateSnapshotTableStatement,
    CreateFunction: CreateFunctionStatement,
    CreateTableFunction: CreateTableFunctionStatement,
    CreateProcedure: CreateProcedureStatement,
    CreateView: CreateViewStatement,
    CreateIndex: CreateIndexStatement,
    CreateModel: CreateModelStatement,
    CreateSchema: CreateSchemaStatement,
    CreateExternalSchema: CreateExternalSchemaStatement,
    CreateConnection: CreateConnectionStatement,
    CreatePropertyGraph: CreatePropertyGraphStatement,
    CreateRowAccessPolicy: CreateRowAccessPolicyStatement,
    CreateEntity: CreateEntityStatement,
    Drop: DropStatement,
    DropRowAccessPolicy: DropRowAccessPolicyStatement,
    DropAllRowAccessPolicies: DropAllRowAccessPoliciesStatement,
    Undrop: UndropStatement,
    GrantOrRevoke: GrantOrRevokeStatement,
    DropEntity: DropEntityStatement,
    Alter: AlterStatement,
    AlterIndex: AlterIndexStatement,
    AlterEntity: AlterEntityStatement,
    Insert: InsertStatement,
    Delete: DeleteStatement,
    Update: UpdateStatement,
    Truncate: TruncateStatement,
    Merge: MergeStatement,
    Begin: BeginStatement,
    SingleAssignment: SingleAssignment,
    SystemVariableAssignment: SystemVariableAssignment,
    AssignmentFromStruct: AssignmentFromStruct,
    Commit: CommitStatement,
    Rollback: RollbackStatement,
    Assert: AssertStatement,
    Call: CallStatement,
    ExecuteImmediate: ExecuteImmediateStatement,
    ExportData: ExportDataStatement,
    ExportModel: ExportModelStatement,
    ExportMetadata: ExportMetadataStatement,
    LoadData: AuxLoadDataStatement,
    BeginEndBlock: BeginEndBlock,
    If: IfStatement,
    Case: CaseStatement,
    While: WhileStatement,
    Repeat: RepeatStatement,
    ForIn: ForInStatement,
    VariableDeclaration: VariableDeclaration,
    Jump: JumpStatement,
    Return: ReturnStatement,
    Raise: RaiseStatement,
    NotSupported: NotSupported,
}
