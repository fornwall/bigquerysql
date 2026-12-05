use super::dump::{Dump, Dumper, node};
use super::query::dump_set_operation_metadata_list;
use super::{
    Alias, Expr, Hint, Identifier, IdentifierList, OrderBy, PathExpression, PostfixTableOperator,
    Quantifier, Query, SampleClause, Select, SetOperationMetadata, Tvf, WhereClause, WithOffset,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    GqlQuery { !graph_table: GraphTableQuery },
    GraphTableQuery {
        ?graph: PathExpression, !body: {GraphTableBody}, ?alias: Alias,
        ..postfix: PostfixTableOperator,
    },
    GqlGraphPatternQuery { ?graph: PathExpression, !pattern: GraphPattern },
    GqlLinearOpsQuery { ?graph: PathExpression, !ops: GqlOperatorList },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GraphTableBody {
    Match {
        match_op: Box<GqlMatch>,
        shape: Option<Box<Select>>,
    },
    Block(GqlOperatorList),
}

impl Dump for GraphTableBody {
    fn dump(&self, d: &mut Dumper) {
        match self {
            GraphTableBody::Match { match_op, shape } => {
                match_op.dump(d);
                d.opt(shape.as_deref());
            }
            GraphTableBody::Block(block) => block.dump(d),
        }
    }
}

node!(GqlOperatorList { ..ops: GqlOperator });

node!(
    enum GqlOperator {
        List(GqlOperatorList),
        Match(Box<GqlMatch>),
        Return(Box<GqlReturn>),
        Let(Box<GqlLet>),
        Filter(Box<GqlFilter>),
        OrderByAndPage(Box<GqlOrderByAndPage>),
        With(Box<GqlWith>),
        For(Box<GqlFor>),
        Sample(Box<GqlSample>),
        NamedCall(Box<GqlNamedCall>),
        InlineSubqueryCall(Box<GqlInlineSubqueryCall>),
        SetOperation(Box<GqlSetOperation>),
        Insert(Box<GqlInsert>),
    }
);

node!(GqlMatch label: |n| if n.optional { "GqlMatch (optional)" } else { "GqlMatch" }, {
    !pattern: GraphPattern, ?hint: Box<Hint>, -optional: bool,
});

node! {
    GqlReturn { !select: Select, ?order_by_and_page: GqlOrderByAndPage },
    GqlNamedCall {
        !tvf: Tvf, ?yield_items: GqlYieldItemList, ?per: IdentifierList, -optional: bool,
    },
    GqlYieldItemList as "YieldItemList" { ..items: GqlYieldItem },
    GqlYieldItem as "ExpressionWithOptAlias" { !name: Identifier, ?alias: Alias },
    GqlInlineSubqueryCall {
        !subquery: Box<Query>, ?names: IdentifierList, -partitioning: bool, -optional: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GqlLet {
    pub defs: Vec<GqlLetVariableDefinition>,
    pub defs_span: Span,
    pub span: Span,
}

impl Dump for GqlLet {
    fn dump(&self, d: &mut Dumper) {
        d.line("GqlLet", self.span);
        d.child(|d| d.list_node("GqlLetVariableDefinitionList", self.defs_span, &self.defs));
    }
}

node! {
    GqlLetVariableDefinition { !name: Identifier, !value: Expr },
    GqlFilter { !where_clause: WhereClause },
    GqlOrderByAndPage { ?order_by: OrderBy, ?page: GqlPage },
    GqlPage { ?offset: GqlPageOffset, ?limit: GqlPageLimit },
    GqlPageOffset { !value: Expr },
    GqlPageLimit { !value: Expr },
    GqlWith { !select: Select },
    GqlFor { !name: Identifier, !expr: Expr, ?with_offset: WithOffset },
    GqlSample { !sample: SampleClause },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GqlSetOperation {
    pub metadata: Vec<SetOperationMetadata>,
    pub inputs: Vec<GqlOperatorList>,
    pub span: Span,
}

impl Dump for GqlSetOperation {
    fn dump(&self, d: &mut Dumper) {
        d.line("GqlSetOperation", self.span);
        d.child(|d| {
            dump_set_operation_metadata_list(d, &self.metadata, self.span);
            d.each(&self.inputs);
        });
    }
}

node! {
    GqlInsert { ..patterns: GraphInsertPathPattern },
    GraphInsertPathPattern { ..elements: GraphInsertElementPattern },
}

node!(
    enum GraphInsertElementPattern {
        Node(GraphInsertNodePattern),
        Edge(GraphInsertEdgePattern),
    }
);

node! {
    GraphInsertNodePattern { !filler: GraphInsertElementPatternFiller },
    GraphInsertEdgePattern {
        !filler: GraphInsertElementPatternFiller, -orientation: EdgeOrientation,
    },
    GraphInsertElementPatternFiller {
        ?name: Identifier, ?label: GraphLabelFilter, ?properties: GraphPropertySpecification,
    },
    GraphPattern { ..paths: GraphPathPattern, ?where_clause: Box<WhereClause> },
}

node!(GraphPathPattern label: |n| if n.parenthesized {
    "ParenthesizedGraphPathPattern"
} else {
    "GraphPathPattern"
}, {
    ?hint: Box<Hint>, ?quantifier: Box<Quantifier>, ?where_clause: Box<WhereClause>,
    ?path_name: Identifier, ?search_prefix: Box<GraphPathSearchPrefix>, ?path_mode: GraphPathMode,
    ..factors: GraphPathBase, -parenthesized: bool,
});

impl GraphPathPattern {
    pub(crate) fn over(factors: Vec<GraphPathBase>, span: Span) -> Self {
        GraphPathPattern {
            hint: None,
            quantifier: None,
            where_clause: None,
            path_name: None,
            search_prefix: None,
            path_mode: None,
            factors,
            parenthesized: false,
            span,
        }
    }
}

node!(
    enum GraphPathBase {
        Node(Box<GraphNodePattern>),
        Edge(Box<GraphEdgePattern>),
        Path(Box<GraphPathPattern>),
    }
);

node!(GraphPathSearchPrefix {
    -kind: GraphPathSearchPrefixKind, ?count: GraphPathSearchPrefixCount,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathSearchPrefixKind {
    Any,
    Shortest,
    Cheapest,
    All,
    AllShortest,
    AllCheapest,
}

node! {
    GraphPathSearchPrefixCount { !count: Expr },
    GraphPathMode { -mode: GraphPathModeKind },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathModeKind {
    Walk,
    Trail,
    Simple,
    Acyclic,
}

node!(GraphNodePattern { !filler: GraphElementPatternFiller });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphEdgePattern {
    pub lhs_hint: Option<Box<Hint>>,
    pub rhs_hint: Option<Box<Hint>>,
    pub filler: Option<GraphElementPatternFiller>,
    pub orientation: EdgeOrientation,
    pub span: Span,
}

impl Dump for GraphEdgePattern {
    fn dump(&self, d: &mut Dumper) {
        d.line("GraphEdgePattern", self.span);
        d.child(|d| {
            if let Some(hint) = &self.lhs_hint {
                d.wrap("GraphLhsHint", hint.span, hint);
            }
            if let Some(hint) = &self.rhs_hint {
                d.wrap("GraphRhsHint", hint.span, hint);
            }
            d.opt(self.filler.as_ref());
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeOrientation {
    Any,
    Left,
    Right,
}

node! {
    GraphElementPatternFiller {
        ?name: Identifier, ?label: GraphLabelFilter, ?properties: GraphPropertySpecification,
        ?where_clause: Box<WhereClause>, ?hint: Box<Hint>, ?cost: Box<Expr>,
    },
    GraphLabelFilter { !expr: GraphLabelExpr },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GraphLabelExpr {
    Label(GraphElementLabel),
    Wildcard { span: Span },
    Operation(Box<GraphLabelOperation>),
}

impl Dump for GraphLabelExpr {
    fn dump(&self, d: &mut Dumper) {
        match self {
            GraphLabelExpr::Label(l) => l.dump(d),
            GraphLabelExpr::Wildcard { span } => d.line("GraphWildcardLabel", *span),
            GraphLabelExpr::Operation(o) => o.dump(d),
        }
    }
}

node!(GraphElementLabel { !name: Identifier });

node!(GraphLabelOperation label: |n| format!("GraphLabelOperation({})", n.op.label()), {
    -op: GraphLabelOp, ..operands: GraphLabelExpr, -parenthesized: bool,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GraphLabelOp {
        Not => "NOT",
        And => "AND",
        Or => "OR",
    }
    fn label(self) -> &'static str;
}

node! {
    GraphPropertySpecification { ..properties: GraphPropertyNameAndValue },
    GraphPropertyNameAndValue { !name: Identifier, !value: Expr },
}
