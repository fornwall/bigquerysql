use std::sync::Arc;

use crate::catalog::{
    GraphEdgeTable, GraphNodeTable, InstalledGraphElementLabel, InstalledGraphPropertyDeclaration,
    PropertyGraph,
};
use crate::error::Span;
use crate::types::Type;

use super::{ComputedColumn, Expr, KeyColumnRef, ResolvedColumn, ResolvedOption, Scan};

/// A graph element pattern's label expression, such as `IS Person|Company`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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

/// A label of the property graph, named in a label expression.
///
/// Equality compares the label by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphLabel {
    pub label: Option<Arc<InstalledGraphElementLabel>>,
    pub label_name: Option<Expr>,
    pub parse_location: Option<Span>,
}

impl PartialEq for GraphLabel {
    fn eq(&self, other: &Self) -> bool {
        arc_options_eq(&self.label, &other.label)
            && self.label_name == other.label_name
            && self.parse_location == other.parse_location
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

/// A node pattern of a graph path, such as `(p:Person)`, matching rows of the
/// node tables its label expression selects.
///
/// Equality compares the element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphNodeScan {
    pub filter_expr: Option<Expr>,
    pub hint_list: Vec<ResolvedOption>,
    pub label_expr: GraphLabelExpr,
    pub target_element_table_list: Vec<Arc<GraphNodeTable>>,
    pub column_list: Vec<ResolvedColumn>,
}

impl PartialEq for GraphNodeScan {
    fn eq(&self, other: &Self) -> bool {
        self.filter_expr == other.filter_expr
            && self.hint_list == other.hint_list
            && self.label_expr == other.label_expr
            && arc_lists_eq(
                &self.target_element_table_list,
                &other.target_element_table_list,
            )
            && self.column_list == other.column_list
    }
}

/// An edge pattern of a graph path, such as `-[e:Knows]->`.
///
/// Equality compares the element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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

impl PartialEq for GraphEdgeScan {
    fn eq(&self, other: &Self) -> bool {
        self.filter_expr == other.filter_expr
            && self.hint_list == other.hint_list
            && self.label_expr == other.label_expr
            && arc_lists_eq(
                &self.target_element_table_list,
                &other.target_element_table_list,
            )
            && self.orientation == other.orientation
            && self.lhs_hint_list == other.lhs_hint_list
            && self.rhs_hint_list == other.rhs_hint_list
            && self.cost_expr == other.cost_expr
            && self.column_list == other.column_list
    }
}

/// The bounds of a quantified path pattern, such as `{1, 3}`; `upper_bound`
/// is `None` when unbounded.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphPathPatternQuantifier {
    pub lower_bound: Expr,
    pub upper_bound: Option<Expr>,
}

/// The kind of a path search prefix: `ANY`, `ANY SHORTEST` or `ANY CHEAPEST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphPathSearchPrefixType {
    Any,
    Shortest,
    Cheapest,
}

/// A path search prefix, which keeps only some of the matching paths.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphPathSearchPrefix {
    pub prefix_type: GraphPathSearchPrefixType,
    /// How many paths to keep per pair of endpoints.
    pub path_count: Option<Expr>,
}

/// A group variable of a quantified path: the array of the values `element`
/// takes across the repetitions.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphMakeArrayVariable {
    pub element: ResolvedColumn,
    pub array: ResolvedColumn,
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

/// A path pattern: node and edge scans, or nested paths, matched in sequence.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphPatternScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input_scan_list: Vec<Scan>,
    pub filter_expr: Option<Expr>,
    pub input_scan: Option<Box<Scan>>,
    /// Whether the match is an `OPTIONAL MATCH`.
    pub optional: bool,
    pub column_list: Vec<ResolvedColumn>,
}

fn arc_options_eq<T>(left: &Option<Arc<T>>, right: &Option<Arc<T>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

fn arc_lists_eq<T>(left: &[Arc<T>], right: &[Arc<T>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| Arc::ptr_eq(left, right))
}

/// A property read of a graph element, such as `p.name`.
///
/// Equality compares the property declaration by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphGetElementProperty {
    pub expr: Box<Expr>,
    pub property: Arc<InstalledGraphPropertyDeclaration>,
    pub ty: Type,
}

impl PartialEq for GraphGetElementProperty {
    fn eq(&self, other: &Self) -> bool {
        self.expr == other.expr
            && Arc::ptr_eq(&self.property, &other.property)
            && self.ty == other.ty
    }
}

/// A read of the rows the previous operator of a graph query produced.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphRefScan {
    pub column_list: Vec<ResolvedColumn>,
}

/// A linear graph query: operators such as `MATCH`, `FILTER` and `RETURN`,
/// each reading the rows of the one before.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphLinearScan {
    pub scan_list: Vec<Scan>,
    pub column_list: Vec<ResolvedColumn>,
}

/// `GRAPH_TABLE(graph ...)`: a graph query over a catalog property graph,
/// used as a table.
///
/// Equality compares the property graph by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphTableScan {
    pub property_graph: Arc<dyn PropertyGraph>,
    pub input_scan: Box<Scan>,
    pub shape_expr_list: Vec<ComputedColumn>,
    pub column_list: Vec<ResolvedColumn>,
}

impl PartialEq for GraphTableScan {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.property_graph, &other.property_graph)
            && self.input_scan == other.input_scan
            && self.shape_expr_list == other.shape_expr_list
            && self.column_list == other.column_list
    }
}

/// A graph `CALL` of a subquery or table-valued function, run once per input row.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphCallScan {
    /// Whether the call was written `OPTIONAL CALL`.
    pub optional: bool,
    pub subquery: Box<Scan>,
    pub input_scan: Box<Scan>,
    /// The input columns the subquery reads.
    pub parameter_list: Vec<KeyColumnRef>,
    pub column_list: Vec<ResolvedColumn>,
}
