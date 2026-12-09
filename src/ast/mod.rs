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
pub use alter::{
    AddColumnAction, AddSubEntityAction, AlterAction, AlterActionList, AlterColumnAction,
    AlterColumnKind, AlterConstraintKind, AlterIndexStatement, AlterKind, AlterStatement,
    AlterSubEntityAction, ColumnPosition,
};
pub use analyze::{AnalyzeStatement, TableAndColumnInfo, TableAndColumnInfoList};
pub use assign::{
    AssignmentFromStruct, ParameterAssignment, SingleAssignment, SystemVariableAssignment,
};
pub use batch::{AbortBatchStatement, RunBatchStatement, StartBatchStatement};
pub use block::{
    BeginEndBlock, CaseStatement, ElseifClause, ElseifClauseList, ExceptionHandler,
    ExceptionHandlerList, ForInStatement, IfStatement, RepeatStatement, UntilClause,
    WhenThenClause, WhenThenClauseList, WhileStatement,
};
pub use column::{
    CheckConstraint, ColumnAttribute, ColumnAttributeList, ColumnDefinition, ColumnInfo,
    ColumnSchema, ColumnSchemaKind, ForeignKey, ForeignKeyAction, ForeignKeyActions,
    ForeignKeyMatch, ForeignKeyReference, GeneratedColumnInfo, GeneratedColumnValue, GeneratedMode,
    IdentityColumnBound, IdentityColumnInfo, PrimaryKey, PrimaryKeyElement, PrimaryKeyElementList,
    StoredMode, StructColumnField, TableConstraint, TableElement, TableElementList,
};
pub use constant::CreateConstantStatement;
pub use create::{
    ClusterBy, ConnectionClause, ConnectionClauseValue, ConnectionKeyValuePair,
    ConnectionKeyValuePairList, CreateConnectionStatement, CreateScope, PartitionBy, SqlSecurity,
    WithConnectionClause,
};
pub use ddl::{
    CloneDataSource, CloneDataSourceList, CloneDataStatement, CopyDataSource,
    CreateExternalTableStatement, CreateLiveTableStatement, CreateSnapshotStatement,
    CreateSnapshotTableStatement, CreateTableStatement, SchemaObjectKind,
    WithPartitionColumnsClause,
};
pub use dml::{
    AssertRowsModified, ColumnList, ConflictAction, ConflictTarget, DeleteStatement,
    DeleteUsingClause, InsertColumnItem, InsertColumnList, InsertMode, InsertSource,
    InsertStatement, InsertValuesRow, InsertValuesRowList, OnConflictClause, ReturningClause,
    TemporalAt, TruncateStatement, UpdateItem, UpdateItemList, UpdateItemValue, UpdateSetValue,
    UpdateStatement, VersionAwareClause, WithOffset, WithTimestamp,
};
pub use drop::{
    DropAllRowAccessPoliciesStatement, DropMode, DropObjectStatement,
    DropPrivilegeRestrictionStatement, DropRowAccessPolicyStatement, DropStatement,
    UndropStatement,
};
pub use entity::{
    AlterEntityStatement, CreateEntityStatement, DropEntityStatement, WithConditionClause,
};
pub use explain::ExplainStatement;
pub use export::{ExportDataStatement, ExportMetadataStatement, ExportModelStatement};
pub use expr::{
    AnySomeAll, BinaryOp, BracedConstructor, BracedConstructorField, BracedConstructorFieldValue,
    BracedConstructorLhs, CallModifiers, ClampedBetweenModifier, Expr, ExpressionWithOptAlias,
    FieldUpdateOperation, FormatClause, HavingModifier, HavingModifierKind, LiteralComponent,
    NewConstructorArg, NewConstructorArgName, NullHandling, PredicateRhs, QuantifiedOp,
    ReplaceFieldsArg, StructConstructorArg, SubqueryModifier, TypedLiteralKind, UnaryOp,
    UnnestExpression, WithReportModifier,
};
pub use from::{
    ForVersionClause, FromClause, GroupRows, Join, JoinCondition, JoinHint, JoinType,
    ParenthesizedJoin, TableExpr, TablePathBase, TablePathExpression, TableSubquery,
};
pub use function::{
    CreateFunctionStatement, CreateProcedureStatement, CreateTableFunctionStatement,
    DeterminismLevel, FunctionBody, FunctionDeclaration, FunctionParameter, FunctionParameterType,
    FunctionParameters, ProcedureParameterMode, SqlFunctionBody, TemplatedParameterType,
    TemplatedTypeKind, TvfSchema, TvfSchemaColumn,
};
pub use grant::{
    AddToRestricteeListClause, AlterPrivilegeRestrictionStatement,
    CreatePrivilegeRestrictionStatement, GrantStatement, PathExpressionList, Privilege, Privileges,
    RemoveFromRestricteeListClause, RestrictToClause, RevokeStatement,
};
pub use graph::{
    EdgeOrientation, GqlDelete, GqlDeleteItem, GqlFilter, GqlFor, GqlGraphPatternQuery,
    GqlInlineSubqueryCall, GqlInsert, GqlLet, GqlLetVariableDefinition, GqlLinearOpsQuery,
    GqlMatch, GqlNamedCall, GqlOperator, GqlOperatorList, GqlOrderByAndPage, GqlPage, GqlPageLimit,
    GqlPageOffset, GqlQuery, GqlRemove, GqlRemoveItem, GqlRemoveLabelItem, GqlRemovePropertyItem,
    GqlReturn, GqlSample, GqlSet, GqlSetAllPropertiesItem, GqlSetItem, GqlSetLabelItem,
    GqlSetOperation, GqlSetPropertyItem, GqlWith, GqlYieldItem, GqlYieldItemList, GraphEdgePattern,
    GraphElementLabel, GraphElementPatternFiller, GraphInsertEdgePattern,
    GraphInsertElementPattern, GraphInsertElementPatternFiller, GraphInsertNodePattern,
    GraphInsertPathPattern, GraphLabelExpr, GraphLabelFilter, GraphLabelOp, GraphLabelOperation,
    GraphNodePattern, GraphPathBase, GraphPathMode, GraphPathModeKind, GraphPathPattern,
    GraphPathSearchPrefix, GraphPathSearchPrefixCount, GraphPathSearchPrefixKind, GraphPattern,
    GraphPropertyNameAndValue, GraphPropertySpecification, GraphTableBody, GraphTableQuery,
};
pub use group_by::{
    GroupBy, GroupByAll, GroupByKind, GroupingItem, GroupingItemKind, GroupingItemOrder,
    GroupingSet, GroupingSetKind, GroupingSetList, RollupOrCube, RollupOrCubeKind,
};
pub use hint::{Hint, HintEntry, HintedStatement};
pub use index::{
    CreateIndexStatement, IndexItemList, IndexItems, IndexStoringExpressionList, IndexType,
    IndexUnnestExpressionList, UnnestExpressionWithOptAliasAndOffset,
};
pub use introspect::{DescribeStatement, ShowStatement};
pub use load::{
    AuxLoadDataFromFilesOptionsList, AuxLoadDataPartitionsClause, AuxLoadDataStatement,
    LoadInsertionMode,
};
pub use match_recognize::{
    AfterMatchSkipClause, AfterMatchSkipTarget, MatchRecognizeClause, Quantifier, QuantifierBound,
    QuantifierKind, QuantifierSymbol, RowPattern, RowPatternAnchor, RowPatternKind, RowPatternOp,
};
pub use merge::{
    MergeAction, MergeActionKind, MergeMatchType, MergeStatement, MergeWhenClause,
    MergeWhenClauseList,
};
pub use model::{AliasedQueryList, CreateModelStatement, InputOutputClause, TransformClause};
pub use modules::{AsOrIntoAlias, ImportKind, ImportStatement, IntoAlias, ModuleStatement};
pub use name::{Alias, Identifier, IdentifierList, IdentifierOrUnpack, PathExpression};
pub use options::{AssignmentOp, OptionsEntry, OptionsList};
pub use pipe::{
    PipeDropList, PipeIfCase, PipeOperator, PipeOperatorKind, PipeRenameItem, PipeSetInput,
    PipeSetItem, RecursiveUnionInput, Subpipeline, SubpipelineStatement,
};
pub use policy::{
    AlterAllRowAccessPoliciesStatement, AlterRowAccessPolicyStatement,
    CreateRowAccessPolicyStatement, FilterUsingClause, GrantToClause, GranteeList,
    RevokeFromClause,
};
pub use property_graph::{
    CreatePropertyGraphStatement, CreatePropertyGraphTypeStatement, GraphDerivedProperty,
    GraphDerivedPropertyList, GraphDynamicLabel, GraphDynamicProperties,
    GraphElementLabelAndProperties, GraphElementLabelAndPropertiesList, GraphElementTable,
    GraphElementTableList, GraphElementType, GraphElementTypeList, GraphInlinedEdgeDefinition,
    GraphInlinedEdgeDirection, GraphNodeReferenceKind, GraphNodeTableReference,
    GraphNodeTypeReference, GraphProperties, GraphPropertiesKind, GraphPropertyDeclaration,
    GraphPropertyDeclarationList,
};
pub use query::{
    AliasedGroupRows, AliasedQuery, AliasedQueryExpression, AliasedQueryModifiers, AllOrDistinct,
    ColumnMatch, ColumnMatchList, ColumnMatchMode, ColumnPropagation, ColumnPropagationMode,
    FromQuery, IntOrUnbounded, Limit, LimitAll, LimitOffset, NullOrder, OrderBy, OrderingDirection,
    OrderingExpression, ParenthesizedQuery, Query, QueryBody, QueryPrimary, QueryStatement,
    RecursionDepthModifier, SetOpType, SetOperation, SetOperationMetadata, WithClause,
    WithClauseEntry,
};
pub use rename::RenameStatement;
pub use schema::{
    CreateDatabaseStatement, CreateExternalSchemaStatement, CreateSchemaStatement,
    CreateSequenceStatement, DefineTableStatement,
};
pub use script::{
    AssertStatement, BreakKeyword, BreakStatement, CallStatement, ContinueKeyword,
    ContinueStatement, ExecuteImmediateStatement, ExecuteIntoClause, ExecuteUsingArgument,
    ExecuteUsingClause, Label, RaiseStatement, ReturnStatement, Script, StatementList,
    VariableDeclaration,
};
pub use select::{
    Having, Qualify, Select, SelectAs, SelectAsMode, SelectColumn, StarExceptList, StarModifiers,
    StarReplaceItem, WhereClause, WithModifier,
};
pub use table_op::{
    PivotClause, PivotExpression, PivotOrUnpivot, PivotValue, PostfixTableOperator,
    RepeatableClause, SampleClause, SampleSize, SampleSuffix, SampleUnit, UnpivotClause,
    UnpivotColumnList, UnpivotInItem, UnpivotInItemLabel, UnpivotNullFilter, WithWeight,
};
pub use tvf::{
    Descriptor, DescriptorColumn, DescriptorColumnList, GraphClause, ModelClause, TableClause,
    TableClauseSource, Tvf, TvfArgument, TvfArgumentValue,
};
pub use txn::{
    BeginStatement, CommitStatement, ReadWriteMode, RollbackStatement, SetTransactionStatement,
    TransactionMode, TransactionModeList,
};
pub use ty::{
    Collate, FunctionTypeArgList, StructField, Type, TypeKind, TypeParameter, TypeParameterList,
};
pub use view::{ColumnWithOptions, ColumnWithOptionsList, CreateViewStatement, ViewKind};
pub use window::{
    BoundaryType, FrameUnit, WindowClause, WindowDefinition, WindowFrame, WindowFrameExpr,
    WindowSpecification,
};

use crate::error::Span;
use dump::{Dump, Dumper};

/// One parsed SQL statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Statement {
    /// The kind of statement and its syntax tree.
    pub kind: StatementKind,
    /// The statement's byte range in the source.
    pub span: Span,
}

macro_rules! statement_kinds {
    (@field boxed $ty:ident) => { Box<$ty> };
    (@field inline $ty:ident) => { $ty };
    (@node boxed $node:ident) => { Box::new($node) };
    (@node inline $node:ident) => { $node };

    ($($variant:ident: $mode:ident $ty:ident => $name:literal,)+) => {
        /// The kinds of statement, each wrapping its syntax node.
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum StatementKind {
            /// A statement preceded by a `@{...}` hint.
            Hinted(Box<HintedStatement>),
            $(#[doc = concat!("`", $name, "`.")] $variant(statement_kinds!(@field $mode $ty)),)+
        }

        impl Dump for Statement {
            fn dump(&self, d: &mut Dumper) {
                match &self.kind {
                    StatementKind::Hinted(inner) => inner.dump(d),
                    $(StatementKind::$variant(inner) => inner.dump(d),)+
                }
            }
        }

        impl StatementKind {
            /// The statement's leading keywords, such as `CREATE TABLE`; a hinted statement reports
            /// those of the statement it hints.
            pub fn name(&self) -> &'static str {
                match self {
                    StatementKind::Hinted(s) => s.statement.kind.name(),
                    $(StatementKind::$variant(_) => $name,)+
                }
            }
        }

        impl<'a> visit::Children<'a> for &'a StatementKind {
            fn push_children(self, out: &mut Vec<visit::Node<'a>>) {
                out.push(match self {
                    StatementKind::Hinted(inner) => visit::Node::HintedStatement(inner),
                    $(StatementKind::$variant(inner) => visit::Node::$ty(inner),)+
                });
            }
        }

        $(
            impl From<$ty> for Statement {
                fn from(node: $ty) -> Self {
                    Statement {
                        span: node.span,
                        kind: StatementKind::$variant(statement_kinds!(@node $mode node)),
                    }
                }
            }
        )+
    };
}

impl From<HintedStatement> for Statement {
    fn from(node: HintedStatement) -> Self {
        Statement {
            span: node.span,
            kind: StatementKind::Hinted(Box::new(node)),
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
    Query: boxed QueryStatement => "SELECT",
    Subpipeline: boxed SubpipelineStatement => "|>",
    CreateTable: boxed CreateTableStatement => "CREATE TABLE",
    CreateExternalTable: boxed CreateExternalTableStatement => "CREATE EXTERNAL TABLE",
    CreateLiveTable: boxed CreateLiveTableStatement => "CREATE LIVE TABLE",
    CreateSnapshotTable: boxed CreateSnapshotTableStatement => "CREATE SNAPSHOT TABLE",
    CreateSnapshot: boxed CreateSnapshotStatement => "CREATE SNAPSHOT SCHEMA",
    CreateFunction: boxed CreateFunctionStatement => "CREATE FUNCTION",
    CreateTableFunction: boxed CreateTableFunctionStatement => "CREATE TABLE FUNCTION",
    CreateProcedure: boxed CreateProcedureStatement => "CREATE PROCEDURE",
    CreateView: boxed CreateViewStatement => "CREATE VIEW",
    CreateIndex: boxed CreateIndexStatement => "CREATE INDEX",
    CreateModel: boxed CreateModelStatement => "CREATE MODEL",
    CreateSchema: boxed CreateSchemaStatement => "CREATE SCHEMA",
    CreateExternalSchema: boxed CreateExternalSchemaStatement => "CREATE EXTERNAL SCHEMA",
    CreateDatabase: boxed CreateDatabaseStatement => "CREATE DATABASE",
    CreateConnection: boxed CreateConnectionStatement => "CREATE CONNECTION",
    CreateSequence: boxed CreateSequenceStatement => "CREATE SEQUENCE",
    CreateConstant: boxed CreateConstantStatement => "CREATE CONSTANT",
    CreatePropertyGraph: boxed CreatePropertyGraphStatement => "CREATE PROPERTY GRAPH",
    CreatePropertyGraphType: boxed CreatePropertyGraphTypeStatement => "CREATE PROPERTY GRAPH TYPE",
    CreateRowAccessPolicy: boxed CreateRowAccessPolicyStatement => "CREATE ROW ACCESS POLICY",
    CreatePrivilegeRestriction: boxed CreatePrivilegeRestrictionStatement => "CREATE PRIVILEGE RESTRICTION",
    CreateEntity: boxed CreateEntityStatement => "CREATE",
    Drop: boxed DropStatement => "DROP",
    DropObject: boxed DropObjectStatement => "DROP",
    DropRowAccessPolicy: boxed DropRowAccessPolicyStatement => "DROP ROW ACCESS POLICY",
    DropAllRowAccessPolicies: boxed DropAllRowAccessPoliciesStatement => "DROP ALL ROW ACCESS POLICIES",
    Undrop: boxed UndropStatement => "UNDROP",
    DropPrivilegeRestriction: boxed DropPrivilegeRestrictionStatement => "DROP",
    Grant: boxed GrantStatement => "GRANT",
    Revoke: boxed RevokeStatement => "REVOKE",
    DropEntity: boxed DropEntityStatement => "DROP",
    Alter: boxed AlterStatement => "ALTER",
    AlterIndex: boxed AlterIndexStatement => "ALTER",
    AlterEntity: boxed AlterEntityStatement => "ALTER",
    AlterRowAccessPolicy: boxed AlterRowAccessPolicyStatement => "ALTER ROW ACCESS POLICY",
    AlterPrivilegeRestriction: boxed AlterPrivilegeRestrictionStatement => "ALTER PRIVILEGE RESTRICTION",
    AlterAllRowAccessPolicies: boxed AlterAllRowAccessPoliciesStatement => "ALTER ALL ROW ACCESS POLICIES",
    Insert: boxed InsertStatement => "INSERT",
    Delete: boxed DeleteStatement => "DELETE",
    Update: boxed UpdateStatement => "UPDATE",
    Truncate: boxed TruncateStatement => "TRUNCATE TABLE",
    Merge: boxed MergeStatement => "MERGE",
    Begin: boxed BeginStatement => "BEGIN TRANSACTION",
    StartBatch: boxed StartBatchStatement => "START BATCH",
    RunBatch: inline RunBatchStatement => "RUN BATCH",
    AbortBatch: inline AbortBatchStatement => "ABORT BATCH",
    SetTransaction: boxed SetTransactionStatement => "SET TRANSACTION",
    SingleAssignment: boxed SingleAssignment => "SET",
    ParameterAssignment: boxed ParameterAssignment => "SET",
    SystemVariableAssignment: boxed SystemVariableAssignment => "SET",
    AssignmentFromStruct: boxed AssignmentFromStruct => "SET",
    Commit: inline CommitStatement => "COMMIT",
    Rollback: inline RollbackStatement => "ROLLBACK",
    Assert: boxed AssertStatement => "ASSERT",
    Call: boxed CallStatement => "CALL",
    ExecuteImmediate: boxed ExecuteImmediateStatement => "EXECUTE IMMEDIATE",
    Import: boxed ImportStatement => "IMPORT",
    Module: boxed ModuleStatement => "MODULE",
    ExportData: boxed ExportDataStatement => "EXPORT DATA",
    ExportModel: boxed ExportModelStatement => "EXPORT MODEL",
    ExportMetadata: boxed ExportMetadataStatement => "EXPORT TABLE METADATA",
    Describe: boxed DescribeStatement => "DESCRIBE",
    Show: boxed ShowStatement => "SHOW",
    Rename: boxed RenameStatement => "RENAME",
    DefineTable: boxed DefineTableStatement => "DEFINE TABLE",
    Analyze: boxed AnalyzeStatement => "ANALYZE",
    Explain: boxed ExplainStatement => "EXPLAIN",
    CloneData: boxed CloneDataStatement => "CLONE DATA",
    LoadData: boxed AuxLoadDataStatement => "LOAD DATA",
    BeginEndBlock: boxed BeginEndBlock => "BEGIN",
    If: boxed IfStatement => "IF",
    Case: boxed CaseStatement => "CASE",
    While: boxed WhileStatement => "WHILE",
    Repeat: boxed RepeatStatement => "REPEAT",
    ForIn: boxed ForInStatement => "FOR IN",
    VariableDeclaration: boxed VariableDeclaration => "DECLARE",
    Break: boxed BreakStatement => "BREAK",
    Continue: boxed ContinueStatement => "CONTINUE",
    Return: inline ReturnStatement => "RETURN",
    Raise: boxed RaiseStatement => "RAISE",
}
