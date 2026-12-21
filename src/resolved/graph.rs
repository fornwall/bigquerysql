use super::tree_types::tree_types;
use super::{ComputedColumn, Expr, KeyColumnRef, ResolvedColumn, ResolvedOption, Scan};
use crate::catalog::{
    GraphEdgeTable, GraphElementLabel, GraphNodeTable, GraphPropertyDeclaration, PropertyGraph,
};
use crate::error::Span;
use crate::types::Type;
use std::sync::Arc;

tree_types! {
    /// A graph element pattern's label expression, such as `IS Person|Company`.
    pub enum GraphLabelExpr {
        Label(GraphLabel),
        /// `%`, which matches any label.
        Wildcard {
            parse_location: Option<Span>,
        },
        /// `!`, `&` or `|` over operands.
        Nary {
            op: GraphLabelLogicalOp,
            operand_list: Vec<GraphLabelExpr>,
            parse_location: Option<Span>,
        },
    }

    /// A label of the property graph, named in a label expression.
    ///
    /// Equality compares the label by identity (`Arc::ptr_eq`).
    pub struct GraphLabel {
        pub label: Option<Arc<GraphElementLabel>>,
        pub label_name: Option<Expr>,
        pub parse_location: Option<Span>,
    }

    /// A node pattern of a graph path, such as `(p:Person)`, matching rows of the
    /// node tables its label expression selects.
    ///
    /// Equality compares the element tables by identity (`Arc::ptr_eq`).
    pub struct GraphNodeScan {
        pub filter_expr: Option<Expr>,
        pub hint_list: Vec<ResolvedOption>,
        pub label_expr: GraphLabelExpr,
        pub target_element_table_list: Vec<Arc<GraphNodeTable>>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// An edge pattern of a graph path, such as `-[e:Knows]->`.
    ///
    /// Equality compares the element tables by identity (`Arc::ptr_eq`).
    pub struct GraphEdgeScan {
        pub filter_expr: Option<Expr>,
        pub hint_list: Vec<ResolvedOption>,
        pub label_expr: GraphLabelExpr,
        pub target_element_table_list: Vec<Arc<GraphEdgeTable>>,
        pub orientation: GraphEdgeOrientation,
        pub lhs_hint_list: Vec<ResolvedOption>,
        pub rhs_hint_list: Vec<ResolvedOption>,
        /// The `COST` expression of a cheapest-path search.
        pub cost_expr: Option<Expr>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// The bounds of a quantified path pattern, such as `{1, 3}`; `upper_bound`
    /// is `None` when unbounded.
    pub struct GraphPathPatternQuantifier {
        pub lower_bound: Expr,
        pub upper_bound: Option<Expr>,
    }

    /// A path search prefix, which keeps only some of the matching paths.
    pub struct GraphPathSearchPrefix {
        pub prefix_type: GraphPathSearchPrefixType,
        /// How many paths to keep per pair of endpoints.
        pub path_count: Option<Expr>,
    }

    /// A group variable of a quantified path: the array of the values `element`
    /// takes across the repetitions.
    pub struct GraphMakeArrayVariable {
        pub element: ResolvedColumn,
        pub array: ResolvedColumn,
    }

    /// A path pattern: node and edge scans, or nested paths, matched in sequence.
    pub struct GraphPathScan {
        pub input_scan_list: Vec<Scan>,
        pub filter_expr: Option<Expr>,
        /// The path variable, as `p` in `p = (a)-[e]->(b)`.
        pub path: Option<ResolvedColumn>,
        /// The column of the path's first node.
        pub head: ResolvedColumn,
        /// The column of the path's last node.
        pub tail: ResolvedColumn,
        pub path_hint_list: Vec<ResolvedOption>,
        pub quantifier: Option<GraphPathPatternQuantifier>,
        pub group_variable_list: Vec<GraphMakeArrayVariable>,
        pub path_mode: Option<GraphPathMode>,
        pub search_prefix: Option<GraphPathSearchPrefix>,
        pub path_cost: Option<GraphPathCost>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// A graph `MATCH`: its comma-separated paths, joined on shared variables
    /// and filtered by `WHERE`.
    pub struct GraphPatternScan {
        pub hint_list: Vec<ResolvedOption>,
        pub input_scan_list: Vec<Scan>,
        pub filter_expr: Option<Expr>,
        pub input_scan: Option<Box<Scan>>,
        /// Whether the match is an `OPTIONAL MATCH`.
        pub optional: bool,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// A property read of a graph element, such as `p.name`.
    ///
    /// Equality compares the property declaration by identity (`Arc::ptr_eq`).
    pub struct GraphGetElementProperty {
        pub expr: Box<Expr>,
        pub property: Arc<GraphPropertyDeclaration>,
        pub ty: Type,
    }

    /// A read of the rows the previous operator of a graph query produced.
    pub struct GraphRefScan {
        pub column_list: Vec<ResolvedColumn>,
    }

    /// A linear graph query: operators such as `MATCH`, `FILTER` and `RETURN`,
    /// each reading the rows of the one before.
    pub struct GraphLinearScan {
        pub scan_list: Vec<Scan>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// `GRAPH_TABLE(graph ...)`: a graph query over a catalog property graph,
    /// used as a table.
    ///
    /// Equality compares the property graph by identity (`Arc::ptr_eq`).
    pub struct GraphTableScan {
        pub property_graph: Arc<dyn PropertyGraph>,
        pub input_scan: Box<Scan>,
        pub shape_expr_list: Vec<ComputedColumn>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// A graph `CALL` of a subquery or table-valued function, run once per input row.
    pub struct GraphCallScan {
        /// Whether the call was written `OPTIONAL CALL`.
        pub optional: bool,
        pub subquery: Box<Scan>,
        pub input_scan: Box<Scan>,
        /// The input columns the subquery reads.
        pub parameter_list: Vec<KeyColumnRef>,
        pub column_list: Vec<ResolvedColumn>,
    }
}

impl GraphLabelExpr {
    /// Where the expression was written.
    pub fn parse_location(&self) -> Option<Span> {
        match self {
            Self::Label(label) => label.parse_location,
            Self::Wildcard { parse_location } | Self::Nary { parse_location, .. } => {
                *parse_location
            }
        }
    }
}

/// The operator of a [`GraphLabelExpr::Nary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphLabelLogicalOp {
    Not,
    And,
    Or,
}

/// The direction an edge pattern is written in: `-[]-`, `<-[]-` or `-[]->`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphEdgeOrientation {
    Any,
    Left,
    Right,
}

/// The kind of a path search prefix: `ANY`, `ANY SHORTEST` or `ANY CHEAPEST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphPathSearchPrefixType {
    Any,
    Shortest,
    Cheapest,
}

/// The path mode, restricting repeated nodes or edges: `WALK`, `TRAIL`,
/// `SIMPLE` or `ACYCLIC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphPathMode {
    Walk,
    Trail,
    Simple,
    Acyclic,
}

/// The common type of the edge costs of a cheapest-path search.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphPathCost {
    pub cost_supertype: Type,
}
