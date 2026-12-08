//! Generic traversal of syntax trees.
//!
//! [`Node`] borrows any syntax node. [`Visitable::descendants`] walks a tree in
//! depth-first preorder, and [`Descendants::skip_children`] prunes the walk
//! below the node it last yielded. [`Visitable::debug_string`] renders a tree
//! with the source text of each node.

use super::*;
use crate::error::Span;
use crate::visit_nodes::visit_nodes;

visit_nodes! {
    tree { parse }

    nodes {
        AlterAction {
            [AddColumn(AddColumnAction), AlterColumn(AlterColumnAction), GrantTo(GrantToClause),
             FilterUsing(FilterUsingClause), RevokeFrom(RevokeFromClause),
             RestrictTo(RestrictToClause), AddToRestricteeList(AddToRestricteeListClause),
             RemoveFromRestricteeList(RemoveFromRestricteeListClause),
             AddSubEntity(AddSubEntityAction), AlterSubEntity(AlterSubEntityAction)]
            SetOptions { options: OptionsList, span: _ },
            SetCollate { collate: Collate, span: _ },
            DropColumn { is_if_exists: _, name: Identifier, span: _ },
            RenameColumn { is_if_exists: _, name: Identifier, new_name: Identifier, span: _ },
            AddConstraint { is_if_not_exists: _, constraint: TableConstraint, span: _ },
            DropConstraint { is_if_exists: _, name: Identifier, span: _ },
            DropPrimaryKey { is_if_exists: _, span: _ },
            AlterConstraint {
                is_if_exists: _, name: Identifier, kind: {AlterConstraintKind}, span: _,
            },
            RenameTo { name: PathExpression, span: _ },
            Rebuild { span: _ },
            SetAs { body: Expr, span: _ },
            SetCondition { condition: Expr, span: _ },
            DropSubEntity { entity_type: Identifier, is_if_exists: _, name: Identifier, span: _ },
        },
        ColumnAttribute {
            [NotNull(_), Hidden(_)]
            PrimaryKey { enforced: _, span: _ },
            ForeignKey { constraint_name: (Identifier), reference: ForeignKeyReference, span: _ },
        },
        ConnectionKeyValuePairList { pairs: [ConnectionKeyValuePair], span: _ },
        CreateRowAccessPolicyStatement {
            name: (PathExpression), target: PathExpression, grant_to: (GrantToClause),
            filter_using: FilterUsingClause, has_access_keyword: _, is_or_replace: _,
            is_if_not_exists: _, span: _,
        },
        Expr {
            [Path(PathExpression), BracedConstructor(BracedConstructor)]
            IntLiteral { text: _, span: _ },
            FloatLiteral { text: _, span: _ },
            StringLiteral { components: [LiteralComponent], value: _, span: _ },
            BytesLiteral { components: [LiteralComponent], value: _, span: _ },
            BoolLiteral { value: _, span: _ },
            NullLiteral { span: _ },
            DefaultLiteral { span: _ },
            TypedLiteral { kind: _, value: Expr, span: _ },
            RangeLiteral { ty: Type, value: Expr, span: _ },
            Parenthesized { inner: Expr, span: _ },
            GraphIsLabeled { expr: Expr, is_not: _, label: GraphLabelExpr, span: _ },
            Unary { op: _, operand: Expr, span: _ },
            Binary { op: _, left: Expr, right: Expr, span: _ },
            BitwiseShift { op: _, left: Expr, right: Expr, shift_loc: _, span: _ },
            FunctionCall {
                name: PathExpression, chained_base: (*Expr), args: [Expr], distinct: _,
                modifiers: (*{CallModifiers}), hint: (*Hint), span: _,
            },
            AnalyticFunctionCall { function: Expr, window: WindowSpecification, span: _ },
            SequenceArg { path: PathExpression, span: _ },
            ModelArg { path: PathExpression, span: _ },
            FunctionRefArg { path: PathExpression, span: _ },
            InputTableArgument { span: _ },
            Lambda { params: Expr, body: Expr, span: _ },
            ExpressionWithAlias { expr: Expr, alias: Alias, span: _ },
            Star { span: _ },
            NamedArgument { name: Identifier, value: Expr, span: _ },
            Concat { operands: [Expr], span: _ },
            And { conjuncts: [Expr], span: _ },
            Or { disjuncts: [Expr], span: _ },
            Between { operand: Expr, low: Expr, high: Expr, negated: _, between_loc: _, span: _ },
            In {
                operand: Expr, hint: (*Hint), rhs: {PredicateRhs}, negated: _, in_loc: _, span: _,
            },
            Quantified {
                left: Expr, op: _, op_loc: _, quantifier: _, quantifier_span: _, hint: (*Hint),
                rhs: {PredicateRhs}, span: _,
            },
            ExpressionSubquery { modifier: _, hint: (*Hint), query: Query, span: _ },
            Case { operand: (*Expr), when_thens: [(Expr, Expr)], else_result: (*Expr), span: _ },
            Cast {
                operand: Expr, type_name: Type, format: (*FormatClause), is_safe: _, span: _,
            },
            WithExpression {
                select_list: [SelectColumn], select_list_span: _, expr: Expr, span: _,
            },
            ArrayElement { array: Expr, position: Expr, bracket_loc: _, span: _ },
            CastOperator { operand: Expr, type_name: Type, is_safe: _, span: _ },
            DotIdentifier { expr: Expr, name: Identifier, span: _ },
            DotGeneralizedField { expr: Expr, path: PathExpression, span: _ },
            Extract { part: Expr, source: Expr, time_zone: (*Expr), span: _ },
            IntervalExpr { value: Expr, part: Identifier, part_to: (Identifier), span: _ },
            ReplaceFields { expr: Expr, args: [ReplaceFieldsArg], span: _ },
            ArrayConstructor { ty: (*Type), elements: [Expr], span: _ },
            StructConstructorWithParens { fields: [Expr], span: _ },
            StructConstructorWithKeyword { ty: (*Type), args: [StructConstructorArg], span: _ },
            BracedNewConstructor { ty: Type, ctor: BracedConstructor, span: _ },
            StructBracedConstructor { ty: (*Type), ctor: BracedConstructor, span: _ },
            TypedBracedConstructor { ty: Type, ctor: BracedConstructor, span: _ },
            BracedConstructorExtendedExpr { expr: Expr, ctor: BracedConstructor, span: _ },
            UpdateConstructor { function: Expr, ctor: BracedConstructor, span: _ },
            NewConstructor { ty: Type, args: [NewConstructorArg], span: _ },
            NamedParameter { name: Identifier, span: _ },
            PositionalParameter { position: _, span: _ },
            Unpack { operand: Expr, span: _ },
            ColumnListSpec { expr: Expr, span: _ },
            SystemVariable { path: PathExpression, span: _ },
        },
        FunctionParameter {
            name: (Identifier), ty: FunctionParameterType, alias: (Alias), default_value: (Expr),
            is_not_aggregate: _, mode: _, span: _,
        },
        GqlLet { defs: [GqlLetVariableDefinition], defs_span: _, span: _ },
        GqlSetOperation { metadata: [SetOperationMetadata], inputs: [GqlOperatorList], span: _ },
        GraphEdgePattern {
            lhs_hint: (*Hint), rhs_hint: (*Hint), filler: (GraphElementPatternFiller),
            orientation: _, span: _,
        },
        GraphLabelExpr {
            [Label(GraphElementLabel), Operation(GraphLabelOperation)]
            Wildcard { span: _ },
        },
        IdentityColumnInfo {
            start_with: (IdentityColumnBound), increment_by: (IdentityColumnBound),
            max_value: (IdentityColumnBound), min_value: (IdentityColumnBound), span: _,
        },
        IndexItemList { items: {IndexItems}, span: _ },
        Join {
            join_type: _, natural: _, join_hint: _, left: TableExpr, hint: (Hint), right: TableExpr,
            op_loc: _, condition: (JoinCondition), span: _,
        },
        JoinCondition {
            []
            On { expr: Expr, span: _ },
            Using { columns: [Identifier], span: _ },
        },
        LiteralComponent { span: _ },
        MatchRecognizeClause {
            options: (OptionsList), partition_by: (PartitionBy), order_by: OrderBy,
            measures: [SelectColumn], measures_span: _, after_match_skip: (AfterMatchSkipClause),
            pattern: RowPattern, definitions: [SelectColumn], definitions_span: _, alias: (Alias),
            span: _,
        },
        ParenthesizedQuery { query: Query, span: _ },
        PivotClause {
            exprs: [PivotExpression], exprs_span: _, for_expr: Expr, values: [PivotValue],
            values_span: _, alias: (Alias), span: _,
        },
        QueryPrimary {
            [Select(Select), Table(TableClause), Parenthesized(ParenthesizedQuery),
             Aliased(AliasedQueryExpression)]
        },
        ReturningClause {
            columns: [SelectColumn], select_list_span: _, action_alias: (Alias), span: _,
        },
        Select {
            hint: (Hint), distinct: _, with_modifier: (WithModifier), select_as: (SelectAs),
            select_list: [SelectColumn], select_list_span: _, from: (FromClause),
            where_clause: (WhereClause), group_by: (GroupBy), having: (Having),
            qualify: (Qualify), window_clause: (WindowClause), span: _,
        },
        SelectColumn {
            []
            Expr { expr: Expr, alias: (Alias), order: (GroupingItemOrder), span: _ },
            Star { span: _ },
            StarWithModifiers { modifiers: StarModifiers, span: _ },
            DotStar { expr: Expr, span: _ },
            DotStarWithModifiers { expr: Expr, modifiers: StarModifiers, span: _ },
        },
        SetOperation { metadata: [SetOperationMetadata], inputs: [QueryPrimary], span: _ },
        SetOperationMetadata {
            op: _, op_span: _, all_or_distinct: _, quantifier_span: _, hint: (Hint),
            column_match: (ColumnMatch), column_propagation: (ColumnPropagation),
            column_list: (ColumnMatchList), span: _,
        },
        StarExceptList { columns: [IdentifierOrUnpack], list_span: _, span: _ },
        Statement { kind: {StatementKind}, span: _ },
        TableExpr {
            [Path(TablePathExpression), Tvf(Tvf), Subquery(TableSubquery),
             ParenthesizedJoin(ParenthesizedJoin), Join(Join), GraphTable(GraphTableQuery),
             GroupRows(GroupRows), PipeJoinLhsPlaceholder(_)]
        },
        TransactionMode {
            []
            ReadWrite { mode: _, span: _ },
            IsolationLevel { levels: [Identifier], span: _ },
        },
        TransformClause { select_list: [SelectColumn], select_list_span: _, span: _ },
        TypeParameter {
            [Literal(Expr), Max(_)]
        },
        UnpivotClause {
            null_filter: _, value_columns: UnpivotColumnList, for_expr: PathExpression,
            in_items: [UnpivotInItem], in_items_span: _, alias: (Alias), span: _,
        },
        WithClause { recursive: _, entries: [{WithClauseEntry}], span: _ },
    }

    declared {
        AbortBatchStatement, AddColumnAction, AddSubEntityAction, AddToRestricteeListClause,
        AfterMatchSkipClause, Alias, AliasedGroupRows, AliasedQuery, AliasedQueryExpression,
        AliasedQueryList, AliasedQueryModifiers, AlterActionList,
        AlterAllRowAccessPoliciesStatement, AlterColumnAction, AlterEntityStatement,
        AlterIndexStatement, AlterPrivilegeRestrictionStatement, AlterRowAccessPolicyStatement,
        AlterStatement, AlterSubEntityAction, AnalyzeStatement, AsOrIntoAlias, AssertRowsModified,
        AssertStatement, AssignmentFromStruct, AuxLoadDataFromFilesOptionsList,
        AuxLoadDataPartitionsClause, AuxLoadDataStatement, BeginEndBlock, BeginStatement,
        BracedConstructor, BracedConstructorField, BracedConstructorFieldValue,
        BracedConstructorLhs, BreakStatement, CallStatement, CaseStatement, CheckConstraint,
        ClampedBetweenModifier, CloneDataSource, CloneDataSourceList, CloneDataStatement, ClusterBy,
        Collate, ColumnAttributeList, ColumnDefinition, ColumnInfo, ColumnList, ColumnMatch,
        ColumnMatchList, ColumnPosition, ColumnPropagation, ColumnSchema, ColumnWithOptions,
        ColumnWithOptionsList, CommitStatement, ConflictTarget, ConnectionClause,
        ConnectionClauseValue, ConnectionKeyValuePair, ContinueStatement, CopyDataSource,
        CreateConnectionStatement, CreateConstantStatement, CreateDatabaseStatement,
        CreateEntityStatement, CreateExternalSchemaStatement, CreateExternalTableStatement,
        CreateFunctionStatement, CreateIndexStatement, CreateLiveTableStatement,
        CreateModelStatement, CreatePrivilegeRestrictionStatement, CreateProcedureStatement,
        CreatePropertyGraphStatement, CreatePropertyGraphTypeStatement, CreateSchemaStatement,
        CreateSequenceStatement, CreateSnapshotStatement, CreateSnapshotTableStatement,
        CreateTableFunctionStatement, CreateTableStatement, CreateViewStatement,
        DefineTableStatement, DeleteStatement, DeleteUsingClause, DescribeStatement, Descriptor, DescriptorColumn,
        DescriptorColumnList, DropAllRowAccessPoliciesStatement, DropEntityStatement,
        DropObjectStatement, DropPrivilegeRestrictionStatement, DropRowAccessPolicyStatement,
        DropStatement, ElseifClause, ElseifClauseList, ExceptionHandler, ExceptionHandlerList,
        ExecuteImmediateStatement, ExecuteIntoClause, ExecuteUsingArgument, ExecuteUsingClause,
        ExplainStatement, ExportDataStatement, ExportMetadataStatement, ExportModelStatement,
        ExpressionWithOptAlias, FilterUsingClause, ForInStatement, ForVersionClause, ForeignKey,
        ForeignKeyActions, ForeignKeyReference, FormatClause, FromClause, FromQuery, FunctionBody,
        FunctionDeclaration, FunctionParameterType, FunctionParameters, FunctionTypeArgList,
        GeneratedColumnInfo, GeneratedColumnValue, GqlFilter, GqlFor, GqlGraphPatternQuery,
        GqlDelete, GqlDeleteItem, GqlInlineSubqueryCall, GqlInsert, GqlLetVariableDefinition,
        GqlLinearOpsQuery, GqlMatch, GqlNamedCall, GqlOperator, GqlOperatorList, GqlOrderByAndPage,
        GqlPage, GqlPageLimit, GqlPageOffset, GqlQuery, GqlRemove, GqlRemoveItem, GqlRemoveLabelItem,
        GqlRemovePropertyItem, GqlReturn, GqlSample, GqlSet, GqlSetAllPropertiesItem, GqlSetItem,
        GqlSetLabelItem, GqlSetPropertyItem, GqlWith, GqlYieldItem, GqlYieldItemList,
        GrantStatement, GrantToClause, GranteeList, GraphClause, GraphDerivedProperty,
        GraphDerivedPropertyList, GraphDynamicLabel, GraphDynamicProperties, GraphElementLabel,
        GraphElementLabelAndProperties, GraphElementLabelAndPropertiesList,
        GraphElementPatternFiller, GraphElementTable, GraphElementTableList, GraphElementType,
        GraphElementTypeList, GraphInlinedEdgeDefinition, GraphInsertEdgePattern,
        GraphInsertElementPattern, GraphInsertElementPatternFiller, GraphInsertNodePattern,
        GraphInsertPathPattern, GraphLabelFilter, GraphLabelOperation, GraphNodePattern,
        GraphNodeTableReference, GraphNodeTypeReference, GraphPathBase, GraphPathMode,
        GraphPathPattern, GraphPathSearchPrefix, GraphPathSearchPrefixCount, GraphPattern,
        GraphProperties, GraphPropertyDeclaration, GraphPropertyDeclarationList,
        GraphPropertyNameAndValue, GraphPropertySpecification, GraphTableQuery, GroupBy, GroupByAll,
        GroupRows, GroupingItem, GroupingItemOrder, GroupingSet, GroupingSetList, Having,
        HavingModifier, Hint, HintEntry, HintedStatement, Identifier, IdentifierList,
        IdentifierOrUnpack, IdentityColumnBound, IfStatement, ImportStatement,
        IndexStoringExpressionList, IndexUnnestExpressionList, InputOutputClause, InsertColumnItem,
        InsertColumnList, InsertSource, InsertStatement, InsertValuesRow, InsertValuesRowList,
        IntOrUnbounded, IntoAlias, Label, Limit, LimitAll, LimitOffset, MergeAction,
        MergeStatement, MergeWhenClause,
        MergeWhenClauseList, ModelClause, ModuleStatement, NewConstructorArg, NewConstructorArgName,
        NullOrder, OnConflictClause, OptionsEntry, OptionsList, OrderBy, OrderingExpression,
        ParameterAssignment, ParenthesizedJoin, PartitionBy, PathExpression, PathExpressionList,
        PipeDropList, PipeIfCase, PipeOperator, PipeRenameItem, PipeSetInput, PipeSetItem,
        PivotExpression, PivotOrUnpivot, PivotValue, PostfixTableOperator, PrimaryKey,
        PrimaryKeyElement, PrimaryKeyElementList, Privilege, Privileges, Qualify, Quantifier,
        QuantifierBound, Query, QueryBody, QueryStatement, RaiseStatement, RecursionDepthModifier,
        RecursiveUnionInput, RemoveFromRestricteeListClause, RenameStatement, RepeatStatement,
        RepeatableClause, ReplaceFieldsArg, RestrictToClause, ReturnStatement, RevokeFromClause,
        RevokeStatement, RollbackStatement, RollupOrCube, RowPattern, RunBatchStatement,
        SampleClause, SampleSize, SampleSuffix, Script, SelectAs, SetTransactionStatement,
        ShowStatement, SingleAssignment, SqlFunctionBody, StarModifiers, StarReplaceItem,
        StartBatchStatement, StatementList, StructColumnField, StructConstructorArg, StructField,
        Subpipeline, SubpipelineStatement, SystemVariableAssignment, TableAndColumnInfo,
        TableAndColumnInfoList, TableClause, TableClauseSource, TableConstraint, TableElement,
        TableElementList, TablePathExpression, TableSubquery, TemplatedParameterType, TemporalAt,
        TransactionModeList, TruncateStatement, Tvf, TvfArgument, TvfArgumentValue, TvfSchema,
        TvfSchemaColumn, Type, TypeParameterList, UndropStatement, UnnestExpression,
        UnnestExpressionWithOptAliasAndOffset, UnpivotColumnList, UnpivotInItem, UnpivotInItemLabel,
        UntilClause, UpdateItem, UpdateItemList, UpdateItemValue, UpdateSetValue, UpdateStatement,
        VariableDeclaration, VersionAwareClause, WhenThenClause, WhenThenClauseList, WhereClause,
        WhileStatement, WindowClause, WindowDefinition, WindowFrame, WindowFrameExpr,
        WindowSpecification, WithConditionClause, WithConnectionClause, WithModifier, WithOffset,
        WithPartitionColumnsClause, WithReportModifier, WithTimestamp, WithWeight,
    }

    flattened {
        AlterColumnKind {
            [SetDataType(ColumnSchema), SetOptions(OptionsList), SetDefault(Expr),
             SetGenerated(GeneratedColumnInfo)]
            DropDefault {},
            DropNotNull {},
            DropGenerated {},
        },
        AlterConstraintKind {
            [SetOptions(OptionsList)]
            Enforcement {},
        },
        CallModifiers {
            null_handling: _, where_clause: (WhereClause), having_modifier: (HavingModifier),
            group_by: (GroupBy), having: (Having), clamped_between: (ClampedBetweenModifier),
            with_report: (WithReportModifier), order_by: (OrderBy), limit_offset: (LimitOffset),
        },
        ColumnSchemaKind {
            [Simple(PathExpression), Array(ColumnSchema), Struct([StructColumnField]),
             Range(ColumnSchema)]
            Map { key: ColumnSchema, value: ColumnSchema },
            Inferred {},
        },
        GraphPropertiesKind {
            [Derived(GraphDerivedPropertyList)]
            NoProperties {},
            AllColumns { except: (ColumnList) },
        },
        GraphTableBody {
            [Block(GqlOperatorList)]
            Match { match_op: GqlMatch, shape: (*Select) },
        },
        GroupByKind {
            [All(GroupByAll), Items([GroupingItem])]
        },
        GroupingItemKind {
            [Expr(Expr), RollupOrCube(RollupOrCube), GroupingSets(GroupingSetList)]
            Empty {},
        },
        GroupingSetKind {
            [Expr(Expr), RollupOrCube(RollupOrCube)]
            Empty {},
        },
        IndexItems {
            [Ordering([OrderingExpression]), AllColumns((*IndexItemList))]
            AutoColumns {},
        },
        MergeActionKind {
            [Update(UpdateItemList)]
            Insert { columns: (ColumnList), row: InsertValuesRow },
            Delete {},
        },
        PipeOperatorKind {
            [Where(WhereClause), Select(Select), Extend(Select), Window(Select),
             LimitOffset(LimitOffset), OrderBy(OrderBy), As(Alias), Finish((Hint)),
             Drop(PipeDropList), Set([PipeSetItem]), Rename([PipeRenameItem]), Assert([Expr]),
             Join(Join), Call(Tvf), Tablesample(SampleClause), Pivot(PivotClause),
             Unpivot(UnpivotClause), MatchRecognize(MatchRecognizeClause),
             ExportData(ExportDataStatement), With(WithClause), CreateTable(CreateTableStatement),
             Insert(InsertStatement)]
            Aggregate { with_modifier: (WithModifier), select: Select },
            Distinct {},
            Describe {},
            StaticDescribe {},
            Log { hint: (Hint), subpipeline: (Subpipeline) },
            Fork { hint: (Hint), subpipelines: [Subpipeline] },
            Tee { hint: (Hint), subpipelines: [Subpipeline] },
            If { hint: (Hint), cases: [PipeIfCase], else_subpipeline: (Subpipeline) },
            SetOperation { metadata: SetOperationMetadata, inputs: [PipeSetInput] },
            RecursiveUnion {
                metadata: SetOperationMetadata, recursion_depth: (RecursionDepthModifier),
                input: RecursiveUnionInput, alias: (Alias),
            },
        },
        PredicateRhs {
            [List([Expr]), Subquery(Query), Unnest(UnnestExpression)]
        },
        QuantifierKind {
            [Symbol(_), Fixed(Expr)]
            Bounded { lower: QuantifierBound, upper: QuantifierBound },
        },
        RowPatternKind {
            [Variable(Identifier), Anchor(_)]
            Empty {},
            Operation { op: _, inputs: [RowPattern] },
            Quantification { operand: RowPattern, quantifier: Quantifier },
        },
        SelectAsMode {
            [TypeName(PathExpression)]
            Struct {},
            Value {},
        },
        TablePathBase {
            [Path(PathExpression), Unnest(UnnestExpression), StringLiteral(Expr)]
        },
        TypeKind {
            [Simple(PathExpression), Array(Type), Struct([StructField]), Range(Type)]
            Map { key: Type, value: Type },
            Function { args: FunctionTypeArgList, result: Type },
        },
        WithClauseEntry {
            [Query(AliasedQuery), GroupRows(AliasedGroupRows)]
        },
    }
}

impl<T: NodeSpan> NodeSpan for Box<T> {
    fn node_span(&self) -> Span {
        (**self).node_span()
    }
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
                TablePathBase::Unnest(_) | TablePathBase::StringLiteral(_) => None,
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
        super::dump::dump_root(&self.as_node(), src)
    }

    /// Renders the parse tree without inline source snippets.
    fn debug_string_without_snippets(&self, src: &str) -> String {
        super::dump::dump_root_without_snippets(&self.as_node(), src)
    }
}
