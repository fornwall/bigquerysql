use super::node::node;
use super::{
    Alias, Expr, Hint, Identifier, IdentifierList, OrderBy, PathExpression, PostfixTableOperator,
    Quantifier, Query, SampleClause, Select, SetOperationMetadataList, Tvf, WhereClause,
    WithOffset,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    /// A graph query used as a query body, as in a `{ [GRAPH name] MATCH ... RETURN ... }`
    /// subquery.
    GqlQuery { graph_table: GraphTableQuery },
    /// `GRAPH_TABLE(graph MATCH ... COLUMNS (...)) [AS alias]` in `FROM`, or the body of a
    /// graph subquery.
    GraphTableQuery {
        graph: Option<PathExpression>, body: GraphTableBody, alias: Option<Alias>,
        postfix: Vec<PostfixTableOperator>,
    },
    /// The graph pattern of an `EXISTS { [GRAPH name] pattern }` subquery.
    GqlGraphPatternQuery { graph: Option<PathExpression>, pattern: GraphPattern },
    /// The operators of an `EXISTS { [GRAPH name] MATCH ... }` subquery.
    GqlLinearOpsQuery { graph: Option<PathExpression>, ops: GqlOperatorList },
    /// The body of a [`GraphTableQuery`].
    kind GraphTableBody {
        /// `MATCH ... [COLUMNS (...)]`.
        Match {
            match_op: Box<GqlMatch>,
            columns: Option<Box<Select>>,
        },
        /// A sequence of graph query operators, ending in `RETURN`.
        Block(GqlOperatorList),
    },
    /// A sequence of graph query operators, or of `NEXT`-separated sequences.
    list GqlOperatorList { GqlOperator },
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
    },
    /// `[OPTIONAL] MATCH pattern`.
    GqlMatch {
        pattern: GraphPattern, hint: Option<Box<Hint>>, -optional: bool,
    } as if *optional { "GqlMatch (optional)" } else { "GqlMatch" },
    /// `RETURN items [ORDER BY ...] [OFFSET ...] [LIMIT ...]`.
    GqlReturn { select: Select, order_by_and_page: Option<GqlOrderByAndPage> },
    /// `[OPTIONAL] CALL [PER (variables)] function(...) [YIELD ...]`.
    GqlNamedCall {
        tvf: Tvf, yield_items: Option<GqlYieldItemList>, per: Option<IdentifierList>,
        -optional: bool,
    },
    /// `YIELD item, ...` of a graph `CALL`.
    list GqlYieldItemList { GqlYieldItem } as "YieldItemList",
    /// One `column [AS alias]` of `YIELD`.
    GqlYieldItem { name: Identifier, alias: Option<Alias> } as "ExpressionWithOptAlias",
    /// `[OPTIONAL] CALL [PER] (variables) { subquery }`; `partitioning` marks the `PER` form.
    GqlInlineSubqueryCall {
        subquery: Box<Query>, names: Option<IdentifierList>, -partitioning: bool, -optional: bool,
    },
    /// `LET name = value, ...`.
    GqlLet { defs: GqlLetVariableDefinitionList },
    /// The definitions of a `LET`.
    list GqlLetVariableDefinitionList { GqlLetVariableDefinition },
    /// One `name = value` of `LET`.
    GqlLetVariableDefinition { name: Identifier, value: Expr },
    /// `FILTER [WHERE] condition`.
    GqlFilter { where_clause: WhereClause },
    /// `[ORDER BY ...] [OFFSET ...] [LIMIT ...]` as a graph operator or after `RETURN`.
    GqlOrderByAndPage { order_by: Option<OrderBy>, page: Option<GqlPage> },
    /// `[OFFSET count] [LIMIT count]` in a graph query.
    GqlPage { offset: Option<GqlPageOffset>, limit: Option<GqlPageLimit> },
    /// `OFFSET count` or `SKIP count` in a graph query.
    GqlPageOffset { value: Expr },
    /// `LIMIT count` in a graph query.
    GqlPageLimit { value: Expr },
    /// `WITH items` between graph operators.
    GqlWith { select: Select },
    /// `FOR name IN array [WITH OFFSET [AS alias]]`.
    GqlFor { name: Identifier, expr: Expr, with_offset: Option<WithOffset> },
    /// `TABLESAMPLE ...` as a graph operator.
    GqlSample { sample: SampleClause },
    /// Graph operator sequences combined with `UNION`, `INTERSECT` or `EXCEPT`.
    GqlSetOperation { metadata: SetOperationMetadataList, inputs: Vec<GqlOperatorList> },
    /// `INSERT path_pattern, ...` in a graph query.
    GqlInsert { patterns: Vec<GraphInsertPathPattern> },
    /// One path of nodes and edges that a graph `INSERT` creates.
    GraphInsertPathPattern { elements: Vec<GraphInsertElementPattern> },
    /// `SET item, ...` in a graph query.
    GqlSet { items: Vec<GqlSetItem> },
    /// `element.property = value` of a graph `SET`.
    GqlSetPropertyItem { property_path: PathExpression, value: Expr },
    /// `element = {property: value, ...}` or `element = {}` of a graph `SET`.
    GqlSetAllPropertiesItem {
        element_variable: Identifier, property_specification: Option<GraphPropertySpecification>,
    },
    /// `element IS label` or `element:label` of a graph `SET`.
    GqlSetLabelItem { element_variable: Identifier, label_name: Identifier },
    /// `REMOVE item, ...` in a graph query.
    GqlRemove { items: Vec<GqlRemoveItem> },
    /// `element.property` of a graph `REMOVE`.
    GqlRemovePropertyItem { property_path: PathExpression },
    /// `element IS label` or `element:label` of a graph `REMOVE`.
    GqlRemoveLabelItem { element_variable: Identifier, label_name: Identifier },
    /// One element variable of a graph `DELETE`.
    GqlDeleteItem { element_variable: Identifier },
    /// One assignment of a graph `SET`.
    enum GqlSetItem {
        Property(GqlSetPropertyItem),
        AllProperties(GqlSetAllPropertiesItem),
        Label(GqlSetLabelItem),
    },
    /// One property or label a graph `REMOVE` takes away.
    enum GqlRemoveItem {
        Property(GqlRemovePropertyItem),
        Label(GqlRemoveLabelItem),
    },
    /// `[DETACH | NODETACH] DELETE element, ...` in a graph query; `is_detach_mode` marks
    /// `DETACH`.
    GqlDelete {
        delete_item_list: Vec<GqlDeleteItem>, -is_detach_mode: bool,
    } as if *is_detach_mode {
        "GqlDelete(DETACH)"
    } else {
        "GqlDelete(NODETACH)"
    },
    /// A node or edge of a graph `INSERT` path.
    enum GraphInsertElementPattern {
        Node(GraphInsertNodePattern),
        Edge(GraphInsertEdgePattern),
    },
    /// `(name :label {property: value, ...})` in a graph `INSERT`.
    GraphInsertNodePattern { filler: GraphInsertElementPatternFiller },
    /// `-[...]->`, `<-[...]-` or `-[...]-` in a graph `INSERT`.
    GraphInsertEdgePattern {
        filler: GraphInsertElementPatternFiller, -orientation: EdgeOrientation,
    },
    /// The variable, label and properties inside a graph `INSERT` element.
    GraphInsertElementPatternFiller {
        name: Option<Identifier>, label: Option<GraphLabelFilter>,
        properties: Option<GraphPropertySpecification>,
    },
    /// The comma-separated path patterns of a `MATCH`, with an optional `WHERE`.
    GraphPattern { paths: Vec<GraphPathPattern>, where_clause: Option<Box<WhereClause>> },
    /// A path pattern, `[name =] [search_prefix] [path_mode] element ...`, or a parenthesized
    /// subpath with an optional quantifier and `WHERE`.
    GraphPathPattern {
        hint: Option<Box<Hint>>, quantifier: Option<Box<Quantifier>>,
        where_clause: Option<Box<WhereClause>>, path_name: Option<Identifier>,
        search_prefix: Option<Box<GraphPathSearchPrefix>>, path_mode: Option<GraphPathMode>,
        factors: Vec<GraphPathBase>, -parenthesized: bool,
    } as if *parenthesized {
        "ParenthesizedGraphPathPattern"
    } else {
        "GraphPathPattern"
    },
}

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

node! {
    /// One element of a path pattern: a node, an edge or a parenthesized subpath.
    enum GraphPathBase {
        Node(Box<GraphNodePattern>),
        Edge(Box<GraphEdgePattern>),
        Path(Box<GraphPathPattern>),
    },
    /// A path search prefix such as `ANY SHORTEST` or `ALL`.
    GraphPathSearchPrefix {
        -kind: GraphPathSearchPrefixKind, count: Option<GraphPathSearchPrefixCount>,
    },
}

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
    GraphPathSearchPrefixCount { count: Expr },
    /// A path mode such as `TRAIL`, optionally followed by `PATH` or `PATHS`.
    GraphPathMode { -mode: GraphPathModeKind },
}

labelled_enum! {
    /// The repetition a [`GraphPathMode`] allows in a path.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GraphPathModeKind {
        /// `WALK`
        Walk => "WALK",
        /// `TRAIL`
        Trail => "TRAIL",
        /// `SIMPLE`
        Simple => "SIMPLE",
        /// `ACYCLIC`
        Acyclic => "ACYCLIC",
    }
    pub fn label(self) -> &'static str;
}

node! {
    /// `(variable :label {property: value} WHERE ...)` in a path pattern.
    GraphNodePattern { filler: GraphElementPatternFiller },
    /// An edge in a path pattern, such as `-[e :label]->`, `<-` or `-`.
    GraphEdgePattern {
        lhs_hint: Option<GraphLhsHint>, rhs_hint: Option<GraphRhsHint>,
        filler: Option<GraphElementPatternFiller>, -orientation: EdgeOrientation,
    },
    /// The hint before an edge pattern.
    GraphLhsHint { hint: Box<Hint> },
    /// The hint after an edge pattern.
    GraphRhsHint { hint: Box<Hint> },
}

labelled_enum! {
    /// The direction an edge pattern matches.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum EdgeOrientation {
        /// `-[...]-`, either direction.
        Any => "ANY",
        /// `<-[...]-`
        Left => "LEFT",
        /// `-[...]->`
        Right => "RIGHT",
    }
    pub fn label(self) -> &'static str;
}

node! {
    /// The variable, label, properties, `WHERE`, hint and `COST` inside a node or edge pattern.
    GraphElementPatternFiller {
        name: Option<Identifier>, label: Option<GraphLabelFilter>,
        properties: Option<GraphPropertySpecification>, where_clause: Option<Box<WhereClause>>,
        hint: Option<Box<Hint>>, cost: Option<Box<Expr>>,
    },
    /// `:label_expression` or `IS label_expression` in an element pattern.
    GraphLabelFilter { expr: GraphLabelExpr },
    /// A label expression.
    enum GraphLabelExpr {
        /// A label name.
        Label(GraphElementLabel),
        /// `%`, any label.
        Wildcard {} as "GraphWildcardLabel",
        /// `!`, `&` or `|` applied to label expressions.
        Operation(Box<GraphLabelOperation>),
    },
    /// A label name in a label expression.
    GraphElementLabel { name: Identifier },
    /// A label expression operator applied to its operands.
    GraphLabelOperation { +op: GraphLabelOp, operands: Vec<GraphLabelExpr>, -parenthesized: bool },
}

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
    pub fn label(self) -> &'static str;
}

node! {
    /// `{name: value, ...}` in an element pattern.
    GraphPropertySpecification { properties: Vec<GraphPropertyNameAndValue> },
    /// One `name: value` of a property specification.
    GraphPropertyNameAndValue { name: Identifier, value: Expr },
}
