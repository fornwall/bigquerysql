use std::sync::Arc;

use crate::catalog::{
    GraphEdgeTable, GraphNodeTable, InstalledGraphElementLabel, InstalledGraphPropertyDeclaration,
    PropertyGraph,
};
use crate::error::Span;
use crate::types::Type;

use super::{ComputedColumn, Expr, KeyColumnRef, ResolvedColumn, ResolvedOption, Scan};

#[derive(Debug, Clone, PartialEq)]
pub enum GraphLabelExpr {
    Label(GraphLabel),
    Wildcard {
        parse_location: Option<Span>,
    },
    Nary {
        op: GraphLabelLogicalOp,
        operand_list: Vec<GraphLabelExpr>,
        parse_location: Option<Span>,
    },
}

impl GraphLabelExpr {
    pub fn parse_location(&self) -> Option<Span> {
        match self {
            Self::Label(label) => label.parse_location,
            Self::Wildcard { parse_location } | Self::Nary { parse_location, .. } => {
                *parse_location
            }
        }
    }
}

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphLabelLogicalOp {
    Not,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphEdgeOrientation {
    Any,
    Left,
    Right,
}

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone)]
pub struct GraphEdgeScan {
    pub filter_expr: Option<Expr>,
    pub hint_list: Vec<ResolvedOption>,
    pub label_expr: GraphLabelExpr,
    pub target_element_table_list: Vec<Arc<GraphEdgeTable>>,
    pub orientation: GraphEdgeOrientation,
    pub lhs_hint_list: Vec<ResolvedOption>,
    pub rhs_hint_list: Vec<ResolvedOption>,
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

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPathPatternQuantifier {
    pub lower_bound: Expr,
    pub upper_bound: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathSearchPrefixType {
    Any,
    Shortest,
    Cheapest,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPathSearchPrefix {
    pub prefix_type: GraphPathSearchPrefixType,
    pub path_count: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphMakeArrayVariable {
    pub element: ResolvedColumn,
    pub array: ResolvedColumn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPathMode {
    Walk,
    Trail,
    Simple,
    Acyclic,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphPathCost {
    pub cost_supertype: Type,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPathScan {
    pub input_scan_list: Vec<Scan>,
    pub filter_expr: Option<Expr>,
    pub path: Option<ResolvedColumn>,
    pub head: ResolvedColumn,
    pub tail: ResolvedColumn,
    pub path_hint_list: Vec<ResolvedOption>,
    pub quantifier: Option<GraphPathPatternQuantifier>,
    pub group_variable_list: Vec<GraphMakeArrayVariable>,
    pub path_mode: Option<GraphPathMode>,
    pub search_prefix: Option<GraphPathSearchPrefix>,
    pub path_cost: Option<GraphPathCost>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphPatternScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input_scan_list: Vec<Scan>,
    pub filter_expr: Option<Expr>,
    pub input_scan: Option<Box<Scan>>,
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

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct GraphRefScan {
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphLinearScan {
    pub scan_list: Vec<Scan>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct GraphCallScan {
    pub optional: bool,
    pub subquery: Box<Scan>,
    pub input_scan: Box<Scan>,
    pub parameter_list: Vec<KeyColumnRef>,
    pub column_list: Vec<ResolvedColumn>,
}
