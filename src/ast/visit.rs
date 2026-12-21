//! Generic traversal of syntax trees.
//!
//! [`Node`] borrows any syntax node. [`Visitable::descendants`] walks a tree in
//! depth-first preorder, and [`Descendants::skip_children`] prunes the walk
//! below the node it last yielded. [`Visitable::debug_string`] renders a tree
//! with the source text of each node.

use super::dump::render;
use super::*;
use crate::error::Span;

/// What the generic traversal needs of a syntax node; the `node!` macro implements it.
pub(crate) trait SyntaxNode {
    /// The node's byte range, with the parentheses around an expression.
    fn node_span(&self) -> Span;

    /// The node's line in [`Visitable::debug_string`] without its span; empty for a node that has
    /// no line.
    fn label(&self, sql: &str) -> String;

    /// Appends the node's direct children to `out`, in the order of the tree.
    fn push_children<'a>(&'a self, out: &mut Vec<Node<'a>>);
}

/// The span from the first of `items`, of which there is at least one, to the last.
pub(crate) fn list_span(items: &[impl SyntaxNode]) -> Span {
    items[0].node_span().to(items[items.len() - 1].node_span())
}

macro_rules! nodes {
    ($($ty:ident),* $(,)?) => {
        /// A borrowed syntax tree node of any type, for generic traversal.
        #[derive(Debug, Clone, Copy)]
        pub enum Node<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a $ty),
            )*
        }

        impl<'a> Node<'a> {
            /// Appends this node's direct children to `out`, in the order of the tree.
            pub fn children(self, out: &mut Vec<Node<'a>>) {
                match self {
                    $(Node::$ty(node) => node.push_children(out),)*
                }
            }

            pub(super) fn label(self, sql: &str) -> String {
                match self {
                    $(Node::$ty(node) => node.label(sql),)*
                }
            }

            /// The node's type name, such as `"Expr"`.
            pub fn kind(self) -> &'static str {
                match self {
                    $(Node::$ty(_) => stringify!($ty),)*
                }
            }

            /// The borrowed node's address, which identifies it within its tree.
            pub fn address(self) -> *const () {
                match self {
                    $(Node::$ty(node) => std::ptr::from_ref(node).cast(),)*
                }
            }

            /// The node's byte range in the original SQL.
            pub fn span(self) -> Span {
                match self {
                    $(Node::$ty(node) => node.node_span(),)*
                }
            }
        }

        $(
            impl Visitable for $ty {
                fn as_node(&self) -> Node<'_> {
                    Node::$ty(self)
                }
            }
        )*
    };
}

nodes! {
    AbortBatchStatement, AddColumnAction, AddSubEntityAction, AddToRestricteeListClause,
    AfterMatchSkipClause, Alias, AliasedGroupRows, AliasedQuery, AliasedQueryExpression,
    AliasedQueryList, AliasedQueryModifiers, AlterAction, AlterActionList,
    AlterAllRowAccessPoliciesStatement, AlterColumnAction, AlterEntityStatement,
    AlterIndexStatement, AlterPrivilegeRestrictionStatement, AlterRowAccessPolicyStatement,
    AlterStatement, AlterSubEntityAction, AnalyzeStatement, AnySomeAllOp, AsOrIntoAlias,
    AssertRowsModified, AssertStatement, AssignmentFromStruct, AuxLoadDataFromFilesOptionsList,
    AuxLoadDataPartitionsClause, AuxLoadDataStatement, BeginEndBlock, BeginStatement,
    BracedConstructor, BracedConstructorField, BracedConstructorFieldValue, BracedConstructorLhs,
    BreakStatement, CallStatement, CaseStatement, CheckConstraint, ClampedBetweenModifier,
    CloneDataSource, CloneDataSourceList, CloneDataStatement, ClusterBy, Collate, ColumnAttribute,
    ColumnAttributeList, ColumnDefinition, ColumnInfo, ColumnList, ColumnMatch, ColumnPosition,
    ColumnPropagation, ColumnSchema, ColumnWithOptions, ColumnWithOptionsList, CommitStatement,
    ConflictTarget, ConnectionClause, ConnectionClauseValue, ConnectionKeyValuePair,
    ConnectionKeyValuePairList, ContinueStatement, CopyDataSource, CreateConnectionStatement,
    CreateConstantStatement, CreateDatabaseStatement, CreateEntityStatement,
    CreateExternalSchemaStatement, CreateExternalTableStatement, CreateFunctionStatement,
    CreateIndexStatement, CreateLiveTableStatement, CreateModelStatement,
    CreatePrivilegeRestrictionStatement, CreateProcedureStatement, CreatePropertyGraphStatement,
    CreatePropertyGraphTypeStatement, CreateRowAccessPolicyStatement, CreateSchemaStatement,
    CreateSequenceStatement, CreateSnapshotStatement, CreateSnapshotTableStatement,
    CreateTableFunctionStatement, CreateTableStatement, CreateViewStatement, DefineTableStatement,
    DeleteStatement, DeleteUsingClause, DescribeStatement, Descriptor, DescriptorColumn,
    DescriptorColumnList, DotStar, DotStarWithModifiers, DropAllRowAccessPoliciesStatement,
    DropEntityStatement, DropObjectStatement, DropPrivilegeRestrictionStatement,
    DropRowAccessPolicyStatement, DropStatement, ElseifClause, ElseifClauseList, ExceptionHandler,
    ExceptionHandlerList, ExecuteImmediateStatement, ExecuteIntoClause, ExecuteUsingArgument,
    ExecuteUsingClause, ExplainStatement, ExportDataStatement, ExportMetadataStatement,
    ExportModelStatement, Expr, ExpressionWithOptAlias, FilterUsingClause, ForInStatement,
    ForVersionClause, ForeignKey, ForeignKeyActions, ForeignKeyReference, FormatClause,
    FromClause, FromQuery, FunctionBody, FunctionDeclaration, FunctionParameter,
    FunctionParameterType, FunctionParameters, FunctionTypeArgList, GeneratedColumnInfo,
    GeneratedColumnValue, GqlDelete, GqlDeleteItem, GqlFilter, GqlFor, GqlGraphPatternQuery,
    GqlInlineSubqueryCall, GqlInsert, GqlLet, GqlLetVariableDefinition,
    GqlLetVariableDefinitionList, GqlLinearOpsQuery, GqlMatch, GqlNamedCall, GqlOperator,
    GqlOperatorList, GqlOrderByAndPage, GqlPage, GqlPageLimit, GqlPageOffset, GqlQuery, GqlRemove,
    GqlRemoveItem, GqlRemoveLabelItem, GqlRemovePropertyItem, GqlReturn, GqlSample, GqlSet,
    GqlSetAllPropertiesItem, GqlSetItem, GqlSetLabelItem, GqlSetOperation, GqlSetPropertyItem,
    GqlWith, GqlYieldItem, GqlYieldItemList, GrantStatement, GrantToClause, GranteeList,
    GraphClause, GraphDerivedProperty, GraphDerivedPropertyList, GraphDynamicLabel,
    GraphDynamicProperties, GraphEdgePattern, GraphElementLabel, GraphElementLabelAndProperties,
    GraphElementLabelAndPropertiesList, GraphElementPatternFiller, GraphElementTable,
    GraphElementTableList, GraphElementType, GraphElementTypeList, GraphInlinedEdgeDefinition,
    GraphInsertEdgePattern, GraphInsertElementPattern, GraphInsertElementPatternFiller,
    GraphInsertNodePattern, GraphInsertPathPattern, GraphLabelExpr, GraphLabelFilter,
    GraphLabelOperation, GraphLhsHint, GraphNodePattern, GraphNodeTableReference,
    GraphNodeTypeReference, GraphPathBase, GraphPathMode, GraphPathPattern, GraphPathSearchPrefix,
    GraphPathSearchPrefixCount, GraphPattern, GraphProperties, GraphPropertyDeclaration,
    GraphPropertyDeclarationList, GraphPropertyNameAndValue, GraphPropertySpecification,
    GraphRhsHint, GraphTableQuery, GroupBy, GroupByAll, GroupRows, GroupingItem,
    GroupingItemOrder, GroupingSet, GroupingSetList, Having, HavingModifier, Hint, HintEntry,
    HintedStatement, Identifier, IdentifierList, IdentifierOrUnpack, IdentifierOrUnpackList,
    IdentityColumnIncrementBy, IdentityColumnInfo, IdentityColumnMaxValue, IdentityColumnMinValue,
    IdentityColumnStartWith, IfStatement, ImportStatement, InList, IndexAllColumns,
    IndexAutoColumns, IndexItem, IndexItemList, IndexStoringExpressionList,
    IndexUnnestExpressionList, InputOutputClause, InsertColumnItem, InsertColumnList,
    InsertSource, InsertStatement, InsertValuesRow, InsertValuesRowList, IntOrUnbounded,
    IntoAlias, Join, JoinCondition, Label, Limit, LimitAll, LimitOffset, LiteralComponent,
    Location, MatchRecognizeClause, MergeAction, MergeStatement, MergeWhenClause,
    MergeWhenClauseList, ModelClause, ModuleStatement, NewConstructorArg, NewConstructorArgName,
    NullOrder, OnConflictClause, OptionsEntry, OptionsList, OrderBy, OrderingExpression,
    ParameterAssignment, ParenthesizedJoin, ParenthesizedQuery, PartitionBy, PathExpression,
    PathExpressionList, PipeIfCase, PipeOperator, PipeRenameItem, PipeSetInput, PipeSetItem,
    PivotClause, PivotExpression, PivotExpressionList, PivotOrUnpivot, PivotValue, PivotValueList,
    PostfixTableOperator, PrimaryKey, PrimaryKeyElement, PrimaryKeyElementList, Privilege,
    Privileges, Qualify, Quantifier, QuantifierBound, Query, QueryBody, QueryPrimary,
    QueryStatement, RaiseStatement, RecursionDepthModifier, RecursiveUnionInput,
    RemoveFromRestricteeListClause, RenameStatement, RepeatStatement, RepeatableClause,
    ReplaceFieldsArg, RestrictToClause, ReturnStatement, ReturningClause, RevokeFromClause,
    RevokeStatement, RollbackStatement, RollupOrCube, RowPattern, RunBatchStatement, SampleClause,
    SampleSize, SampleSuffix, Script, Select, SelectAs, SelectColumn, SelectList, SetOperation,
    SetOperationAllOrDistinct, SetOperationMetadata, SetOperationMetadataList, SetOperationType,
    SetTransactionStatement, ShowStatement, SingleAssignment, SqlFunctionBody, Star,
    StarExceptList, StarModifiers, StarReplaceItem, StarWithModifiers, StartBatchStatement,
    Statement, StatementList, StructColumnField, StructConstructorArg, StructField, Subpipeline,
    SubpipelineStatement, SystemVariableAssignment, TableAndColumnInfo, TableAndColumnInfoList,
    TableClause, TableClauseSource, TableConstraint, TableElement, TableElementList, TableExpr,
    TablePathBase, TablePathExpression, TableSubquery, TemplatedParameterType, TemporalAt,
    TransactionMode, TransactionModeList, TransformClause, TruncateStatement, Tvf, TvfArgument,
    TvfArgumentValue, TvfSchema, TvfSchemaColumn, Type, TypeParameter, TypeParameterList,
    UndropStatement, UnnestExpression, UnnestExpressionWithOptAliasAndOffset, UnpivotClause,
    UnpivotColumnList, UnpivotInItem, UnpivotInItemLabel, UnpivotInItemList, UntilClause,
    UpdateItem, UpdateItemList, UpdateItemValue, UpdateSetValue, UpdateStatement,
    VariableDeclaration, VersionAwareClause, WhenThenClause, WhenThenClauseList, WhereClause,
    WhileStatement, WindowClause, WindowDefinition, WindowFrame, WindowFrameExpr,
    WindowSpecification, WithClause, WithClauseEntry, WithConditionClause, WithConnectionClause,
    WithModifier, WithOffset, WithPartitionColumnsClause, WithReportModifier, WithTimestamp,
    WithWeight,
}

impl<'a> Node<'a> {
    /// Walks this node and its descendants in depth-first preorder.
    pub fn descendants(self) -> Descendants<'a> {
        Descendants {
            stack: vec![(self, 0)],
            pending: None,
            children: Vec::new(),
            depth: 0,
        }
    }

    /// Returns an expression node, excluding parenthesis-only wrappers.
    pub fn as_expr(self) -> Option<&'a Expr> {
        match self {
            Node::Expr(Expr::Parenthesized { .. }) => None,
            Node::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// Returns an expression node, including parenthesis-only wrappers.
    pub fn as_expr_raw(self) -> Option<&'a Expr> {
        match self {
            Node::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// The table path of a `FROM` item or of a DML statement's target.
    pub fn as_table_path(self) -> Option<&'a PathExpression> {
        match self {
            Node::TablePathExpression(table) => match &table.base {
                TablePathBase::Path(path) => Some(path),
                _ => None,
            },
            Node::InsertStatement(stmt) => super::catalog_paths::path(&stmt.target),
            Node::DeleteStatement(stmt) => super::catalog_paths::path(&stmt.target),
            Node::UpdateStatement(stmt) => super::catalog_paths::path(&stmt.target),
            Node::MergeStatement(stmt) => Some(&stmt.target),
            _ => None,
        }
    }

    /// The identifier, if this node is one.
    pub fn as_identifier(self) -> Option<&'a Identifier> {
        match self {
            Node::Identifier(id) => Some(id),
            _ => None,
        }
    }

    /// The path expression, if this node is one.
    pub fn as_path(self) -> Option<&'a PathExpression> {
        match self {
            Node::PathExpression(path) => Some(path),
            _ => None,
        }
    }
}

/// A depth-first preorder traversal that includes the starting node.
#[derive(Debug)]
pub struct Descendants<'a> {
    stack: Vec<(Node<'a>, usize)>,
    pending: Option<(Node<'a>, usize)>,
    children: Vec<Node<'a>>,
    depth: usize,
}

impl Descendants<'_> {
    /// Skips the children of the most recently yielded node.
    pub fn skip_children(&mut self) {
        self.pending = None;
    }

    /// Returns the depth of the most recently yielded node; the starting node has depth zero.
    pub fn depth(&self) -> usize {
        self.depth
    }
}

impl<'a> Iterator for Descendants<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        if let Some((node, depth)) = self.pending.take() {
            self.children.clear();
            node.children(&mut self.children);
            self.stack.extend(
                self.children
                    .drain(..)
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
        let (node, depth) = self.stack.pop()?;
        self.depth = depth;
        self.pending = Some((node, depth));
        Some(node)
    }
}

/// Provides common traversal and diagnostic rendering for parsed nodes.
pub trait Visitable {
    /// Borrows this value as a generic parsed node.
    fn as_node(&self) -> Node<'_>;

    /// Walks this node and its descendants in depth-first preorder.
    fn descendants(&self) -> Descendants<'_> {
        self.as_node().descendants()
    }

    /// Renders the parse tree with source snippets from the original SQL.
    fn debug_string(&self, src: &str) -> String {
        render(self.as_node(), src, true)
    }

    /// Renders the parse tree without inline source snippets.
    fn debug_string_without_snippets(&self, src: &str) -> String {
        render(self.as_node(), src, false)
    }
}
