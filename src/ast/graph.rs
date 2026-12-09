use super::dump::{Dump, Dumper};
use super::node::node;
use super::query::dump_set_operation_metadata_list;
use super::{
    Alias, Expr, Hint, Identifier, IdentifierList, OrderBy, PathExpression, PostfixTableOperator,
    Quantifier, Query, SampleClause, Select, SetOperationMetadata, Tvf, WhereClause, WithOffset,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    /// A graph query used as a query body, as in a `{ [GRAPH name] MATCH ... RETURN ... }`
    /// subquery.
    GqlQuery { !graph_table: GraphTableQuery },
    /// `GRAPH_TABLE(graph MATCH ... COLUMNS (...)) [AS alias]` in `FROM`, or the body of a
    /// graph subquery.
    GraphTableQuery {
        ?graph: PathExpression, !body: {GraphTableBody}, ?alias: Alias,
        ..postfix: PostfixTableOperator,
    },
    /// The graph pattern of an `EXISTS { [GRAPH name] pattern }` subquery.
    GqlGraphPatternQuery { ?graph: PathExpression, !pattern: GraphPattern },
    /// The operators of an `EXISTS { [GRAPH name] MATCH ... }` subquery.
    GqlLinearOpsQuery { ?graph: PathExpression, !ops: GqlOperatorList },
}

/// The body of a [`GraphTableQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum GraphTableBody {
    /// `MATCH ... [COLUMNS (...)]`; `shape` holds the `COLUMNS` list.
    Match {
        match_op: Box<GqlMatch>,
        shape: Option<Box<Select>>,
    },
    /// A sequence of graph query operators, ending in `RETURN`.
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

node!(
    /// A sequence of graph query operators, or of `NEXT`-separated sequences.
    GqlOperatorList { ..ops: GqlOperator }
);

node!(
    /// One graph query operator, such as `MATCH`, `LET`, `FILTER` or `RETURN`.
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
        Set(Box<GqlSet>),
        Remove(Box<GqlRemove>),
        Delete(Box<GqlDelete>),
    }
);

node!(
    /// `[OPTIONAL] MATCH pattern`.
    GqlMatch label: |n| if n.optional { "GqlMatch (optional)" } else { "GqlMatch" }, {
        !pattern: GraphPattern, ?hint: Box<Hint>, -optional: bool,
    }
);

node! {
    /// `RETURN items [ORDER BY ...] [OFFSET ...] [LIMIT ...]`.
    GqlReturn { !select: Select, ?order_by_and_page: GqlOrderByAndPage },
    /// `[OPTIONAL] CALL [PER (variables)] function(...) [YIELD ...]`.
    GqlNamedCall {
        !tvf: Tvf, ?yield_items: GqlYieldItemList, ?per: IdentifierList, -optional: bool,
    },
    /// `YIELD item, ...` of a graph `CALL`.
    GqlYieldItemList as "YieldItemList" { ..items: GqlYieldItem },
    /// One `column [AS alias]` of `YIELD`.
    GqlYieldItem as "ExpressionWithOptAlias" { !name: Identifier, ?alias: Alias },
    /// `[OPTIONAL] CALL [PER] (variables) { subquery }`; `partitioning` marks the `PER` form.
    GqlInlineSubqueryCall {
        !subquery: Box<Query>, ?names: IdentifierList, -partitioning: bool, -optional: bool,
    },
}

/// `LET name = value, ...`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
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
    /// One `name = value` of `LET`.
    GqlLetVariableDefinition { !name: Identifier, !value: Expr },
    /// `FILTER [WHERE] condition`.
    GqlFilter { !where_clause: WhereClause },
    /// `[ORDER BY ...] [OFFSET ...] [LIMIT ...]` as a graph operator or after `RETURN`.
    GqlOrderByAndPage { ?order_by: OrderBy, ?page: GqlPage },
    /// `[OFFSET count] [LIMIT count]` in a graph query.
    GqlPage { ?offset: GqlPageOffset, ?limit: GqlPageLimit },
    /// `OFFSET count` or `SKIP count` in a graph query.
    GqlPageOffset { !value: Expr },
    /// `LIMIT count` in a graph query.
    GqlPageLimit { !value: Expr },
    /// `WITH items` between graph operators.
    GqlWith { !select: Select },
    /// `FOR name IN array [WITH OFFSET [AS alias]]`.
    GqlFor { !name: Identifier, !expr: Expr, ?with_offset: WithOffset },
    /// `TABLESAMPLE ...` as a graph operator.
    GqlSample { !sample: SampleClause },
}

/// Graph operator sequences combined with `UNION`, `INTERSECT` or `EXCEPT`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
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
    /// `INSERT path_pattern, ...` in a graph query.
    GqlInsert { ..patterns: GraphInsertPathPattern },
    /// One path of nodes and edges that a graph `INSERT` creates.
    GraphInsertPathPattern { ..elements: GraphInsertElementPattern },
}

node! {
    /// `SET item, ...` in a graph query.
    GqlSet { ..items: GqlSetItem },
    /// `element.property = value` of a graph `SET`.
    GqlSetPropertyItem { !property_path: PathExpression, !value: Expr },
    /// `element = {property: value, ...}` or `element = {}` of a graph `SET`.
    GqlSetAllPropertiesItem {
        !element_variable: Identifier, ?property_specification: GraphPropertySpecification,
    },
    /// `element IS label` or `element:label` of a graph `SET`.
    GqlSetLabelItem { !element_variable: Identifier, !label_name: Identifier },
    /// `REMOVE item, ...` in a graph query.
    GqlRemove { ..items: GqlRemoveItem },
    /// `element.property` of a graph `REMOVE`.
    GqlRemovePropertyItem { !property_path: PathExpression },
    /// `element IS label` or `element:label` of a graph `REMOVE`.
    GqlRemoveLabelItem { !element_variable: Identifier, !label_name: Identifier },
    /// One element variable of a graph `DELETE`.
    GqlDeleteItem { !element_variable: Identifier },
}

node!(
    /// One assignment of a graph `SET`.
    enum GqlSetItem {
        Property(GqlSetPropertyItem),
        AllProperties(GqlSetAllPropertiesItem),
        Label(GqlSetLabelItem),
    }
);

node!(
    /// One property or label a graph `REMOVE` takes away.
    enum GqlRemoveItem {
        Property(GqlRemovePropertyItem),
        Label(GqlRemoveLabelItem),
    }
);

node!(
    /// `[DETACH | NODETACH] DELETE element, ...` in a graph query; `is_detach_mode` marks
    /// `DETACH`.
    GqlDelete label: |n| if n.is_detach_mode { "GqlDelete(DETACH)" } else { "GqlDelete(NODETACH)" }, {
        ..delete_item_list: GqlDeleteItem, -is_detach_mode: bool,
    }
);

node!(
    /// A node or edge of a graph `INSERT` path.
    enum GraphInsertElementPattern {
        Node(GraphInsertNodePattern),
        Edge(GraphInsertEdgePattern),
    }
);

node! {
    /// `(name :label {property: value, ...})` in a graph `INSERT`.
    GraphInsertNodePattern { !filler: GraphInsertElementPatternFiller },
    /// `-[...]->`, `<-[...]-` or `-[...]-` in a graph `INSERT`.
    GraphInsertEdgePattern {
        !filler: GraphInsertElementPatternFiller, -orientation: EdgeOrientation,
    },
    /// The variable, label and properties inside a graph `INSERT` element.
    GraphInsertElementPatternFiller {
        ?name: Identifier, ?label: GraphLabelFilter, ?properties: GraphPropertySpecification,
    },
    /// The comma-separated path patterns of a `MATCH`, with an optional `WHERE`.
    GraphPattern { ..paths: GraphPathPattern, ?where_clause: Box<WhereClause> },
}

node!(
    /// A path pattern, `[name =] [search_prefix] [path_mode] element ...`, or a parenthesized
    /// subpath with an optional quantifier and `WHERE`.
    GraphPathPattern label: |n| if n.parenthesized {
        "ParenthesizedGraphPathPattern"
    } else {
        "GraphPathPattern"
    }, {
        ?hint: Box<Hint>, ?quantifier: Box<Quantifier>, ?where_clause: Box<WhereClause>,
        ?path_name: Identifier, ?search_prefix: Box<GraphPathSearchPrefix>,
        ?path_mode: GraphPathMode, ..factors: GraphPathBase, -parenthesized: bool,
    }
);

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
    /// One element of a path pattern: a node, an edge or a parenthesized subpath.
    enum GraphPathBase {
        Node(Box<GraphNodePattern>),
        Edge(Box<GraphEdgePattern>),
        Path(Box<GraphPathPattern>),
    }
);

node!(
    /// A path search prefix such as `ANY SHORTEST` or `ALL`.
    GraphPathSearchPrefix {
        -kind: GraphPathSearchPrefixKind, ?count: GraphPathSearchPrefixCount,
    }
);

/// Which paths a [`GraphPathSearchPrefix`] selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathSearchPrefixKind {
    /// `ANY [count]`
    Any,
    /// `ANY SHORTEST`
    Shortest,
    /// `ANY CHEAPEST`
    Cheapest,
    /// `ALL`
    All,
    /// `ALL SHORTEST`
    AllShortest,
    /// `ALL CHEAPEST`
    AllCheapest,
}

node! {
    /// The number of paths a search prefix such as `ANY 3` selects.
    GraphPathSearchPrefixCount { !count: Expr },
    /// A path mode such as `TRAIL`, optionally followed by `PATH` or `PATHS`.
    GraphPathMode { -mode: GraphPathModeKind },
}

/// The repetition a [`GraphPathMode`] allows in a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathModeKind {
    /// `WALK`
    Walk,
    /// `TRAIL`
    Trail,
    /// `SIMPLE`
    Simple,
    /// `ACYCLIC`
    Acyclic,
}

node!(
    /// `(variable :label {property: value} WHERE ...)` in a path pattern.
    GraphNodePattern { !filler: GraphElementPatternFiller }
);

/// An edge in a path pattern, such as `-[e :label]->`, `<-` or `-`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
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

/// The direction an edge pattern matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeOrientation {
    /// `-[...]-`, either direction.
    Any,
    /// `<-[...]-`
    Left,
    /// `-[...]->`
    Right,
}

node! {
    /// The variable, label, properties, `WHERE`, hint and `COST` inside a node or edge pattern.
    GraphElementPatternFiller {
        ?name: Identifier, ?label: GraphLabelFilter, ?properties: GraphPropertySpecification,
        ?where_clause: Box<WhereClause>, ?hint: Box<Hint>, ?cost: Box<Expr>,
    },
    /// `:label_expression` or `IS label_expression` in an element pattern.
    GraphLabelFilter { !expr: GraphLabelExpr },
}

/// A label expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum GraphLabelExpr {
    /// A label name.
    Label(GraphElementLabel),
    /// `%`, any label.
    Wildcard { span: Span },
    /// `!`, `&` or `|` applied to label expressions.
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

node!(
    /// A label name in a label expression.
    GraphElementLabel { !name: Identifier }
);

node!(
    /// A label expression operator applied to its operands.
    GraphLabelOperation label: |n| format!("GraphLabelOperation({})", n.op.label()), {
        -op: GraphLabelOp, ..operands: GraphLabelExpr, -parenthesized: bool,
    }
);

labelled_enum! {
    /// A label expression operator.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GraphLabelOp {
        /// `!`
        Not => "NOT",
        /// `&`
        And => "AND",
        /// `|`
        Or => "OR",
    }
    fn label(self) -> &'static str;
}

node! {
    /// `{name: value, ...}` in an element pattern.
    GraphPropertySpecification { ..properties: GraphPropertyNameAndValue },
    /// One `name: value` of a property specification.
    GraphPropertyNameAndValue { !name: Identifier, !value: Expr },
}
