use super::tree_types::tree_types;
use super::{Expr, NodeSource, ResolvedColumn, ResolvedOption, Scan, Spine};
use crate::catalog::{
    Column, GraphEdgeTable, GraphElementTable, GraphPropertyValue, TableValuedFunction,
};
use std::sync::Arc;

tree_types! {
    /// A table argument of a table-valued function call.
    pub struct RelationArgument {
        pub scan: Spine<Scan>,
        /// The columns of `scan` passed to the function, in argument order.
        pub argument_column_list: Vec<ResolvedColumn> as read,
        /// The names and types that the function sees `argument_column_list` by.
        pub schema: Vec<Column>,
    }

    /// One argument of a table-valued function call.
    pub enum TvfArgument {
        /// An optional argument the call left out.
        Omitted,
        Expr(Expr),
        Relation(Box<RelationArgument>),
    }

    /// A call of a table-valued function in `FROM`.
    pub struct TvfScan {
        pub hint_list: Vec<ResolvedOption>,
        pub tvf: TableValuedFunctionIdentity,
        pub argument_list: Vec<TvfArgument>,
        /// The columns that the call returns; a value table has one without a name.
        pub result_schema: Vec<Column>,
        /// For each entry of `column_list`, its index in `result_schema`.
        pub column_index_list: Vec<usize>,
        pub alias: Option<Arc<str>>,
        pub node_source: Option<NodeSource>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// The table-valued function a [`TvfScan`] calls.
    pub enum TableValuedFunctionIdentity {
        Builtin(super::BuiltinTableValuedFunction),
        /// `GRAPH_EXPAND`, with the expansion it resolved to.
        GraphExpand(GraphExpandCall),
        Catalog(Arc<dyn TableValuedFunction>),
    }

    /// What a `GRAPH_EXPAND` call expands a property graph to: the rows of one
    /// node table, left joined to those of the node tables that its edges lead to.
    ///
    /// The result columns are `values`, then the `edge_values` and `values` of each join.
    pub struct GraphExpandCall {
        pub node_table: Arc<GraphElementTable>,
        pub values: Vec<GraphPropertyValue>,
        pub joins: Vec<GraphExpandJoin>,
    }

    /// An edge that a [`GraphExpandCall`] follows from one of its node tables to another.
    pub struct GraphExpandJoin {
        /// The join whose node table the edge starts from, an earlier one; `None` for the
        /// node table of the call.
        pub from: Option<usize>,
        pub edge_table: Arc<GraphEdgeTable>,
        pub edge_values: Vec<GraphPropertyValue>,
        /// The node table the edge leads to.
        pub node_table: Arc<GraphElementTable>,
        pub values: Vec<GraphPropertyValue>,
        /// The equalities that join the edge to the node table it starts from.
        pub from_keys: Vec<GraphExpandJoinKey>,
        /// The equalities that join the edge to `node_table`.
        pub to_keys: Vec<GraphExpandJoinKey>,
    }

    /// One equality of a join: a value of a node table against a value of the edge.
    pub struct GraphExpandJoinKey {
        pub node: GraphPropertyValue,
        pub edge: GraphPropertyValue,
    }
}

impl TvfArgument {
    /// The scalar argument's expression, if it is one.
    pub fn as_expr(&self) -> Option<&Expr> {
        match self {
            Self::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// The table argument, if it is one.
    pub fn as_relation(&self) -> Option<&RelationArgument> {
        match self {
            Self::Relation(relation) => Some(relation),
            _ => None,
        }
    }
}
