use std::sync::Arc;

use crate::catalog::{
    Column, Connection, GraphEdgeTable, GraphNodeTable, GraphPropertyValue,
    InstalledGraphElementTable, InstalledGraphNodeTableReference, Model, TableValuedFunction,
    TableValuedFunctionSignature,
};
use crate::types::Type;

use super::{Expr, NodeSource, ResolvedColumn, ResolvedOption, ScanSpine, Value};
use crate::labelled_enum::labelled_enum;

/// The table-valued function a [`TvfScan`] calls.
///
/// Equality compares a catalog function by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum TableValuedFunctionIdentity {
    Builtin(super::BuiltinTableValuedFunction),
    /// `GRAPH_EXPAND`, with the expansion it resolved to.
    GraphExpand(GraphExpandCall),
    Catalog(Arc<dyn TableValuedFunction>),
}

impl PartialEq for TableValuedFunctionIdentity {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Builtin(left), Self::Builtin(right)) => left == right,
            (Self::GraphExpand(left), Self::GraphExpand(right)) => left == right,
            (Self::Catalog(left), Self::Catalog(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }
}

/// What a `GRAPH_EXPAND` call expands a property graph to: the rows of one
/// node table, optionally joined over one edge table to a second node table.
///
/// Equality compares element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
pub struct GraphExpandCall {
    node_table: Arc<GraphNodeTable>,
    values: Vec<GraphPropertyValue>,
    joined: Option<GraphExpandJoin>,
}

/// Which way an expansion walks an edge: a reversed edge is entered at its
/// destination node table and left at its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GraphEdgeDirection {
    Forward,
    Reverse,
}

impl GraphEdgeDirection {
    /// The edge's reference to the node table the walk enters it from.
    pub fn entered(self, edge: &GraphEdgeTable) -> &InstalledGraphNodeTableReference {
        match self {
            Self::Forward => edge.source(),
            Self::Reverse => edge.destination(),
        }
    }

    /// The edge's reference to the node table the walk leaves it for.
    pub fn left(self, edge: &GraphEdgeTable) -> &InstalledGraphNodeTableReference {
        match self {
            Self::Forward => edge.destination(),
            Self::Reverse => edge.source(),
        }
    }
}

/// One equality of a join: a value of a node table against a value of the edge.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphExpandJoinKey {
    pub node: GraphPropertyValue,
    pub edge: GraphPropertyValue,
}

/// The edge a [`GraphExpandCall`] follows from its node table to a second one.
///
/// Equality compares element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
pub struct GraphExpandJoin {
    edge_table: Arc<GraphEdgeTable>,
    direction: GraphEdgeDirection,
    edge_values: Vec<GraphPropertyValue>,
    node_table: Arc<GraphNodeTable>,
    values: Vec<GraphPropertyValue>,
    entered_keys: Vec<GraphExpandJoinKey>,
    left_keys: Vec<GraphExpandJoinKey>,
}

impl GraphExpandCall {
    /// An expansion of `node_table` publishing `values`, optionally joined to a second table.
    ///
    /// # Panics
    ///
    /// If a value reads a column its element table lacks, or if `joined` does
    /// not walk from `node_table` to its own node table.
    pub fn new(
        node_table: Arc<GraphNodeTable>,
        values: Vec<GraphPropertyValue>,
        joined: Option<GraphExpandJoin>,
    ) -> Self {
        assert_reads_own_columns(node_table.element(), &values);
        if let Some(joined) = &joined {
            assert_reads_own_columns(joined.edge_table.element(), &joined.edge_values);
            assert_reads_own_columns(joined.node_table.element(), &joined.values);
            let edge = &joined.edge_table;
            let entered = joined.direction.entered(edge).node_table();
            let left = joined.direction.left(edge).node_table();
            assert!(
                Arc::ptr_eq(entered, &node_table) && Arc::ptr_eq(left, &joined.node_table),
                "GRAPH_EXPAND joins `{}` to `{}` over the edge table `{}`, which that direction \
                 walks from `{}` to `{}`: a call naming any other pair would answer columns in \
                 an order the service does not",
                node_table.name(),
                joined.node_table.name(),
                edge.name(),
                entered.name(),
                left.name(),
            );
        }
        GraphExpandCall {
            node_table,
            values,
            joined,
        }
    }

    /// The node table the expansion starts from.
    pub fn node_table(&self) -> &Arc<GraphNodeTable> {
        &self.node_table
    }

    /// The values published from the starting node table, in result column order.
    pub fn values(&self) -> &[GraphPropertyValue] {
        &self.values
    }

    /// The edge followed to a second node table, if any.
    pub fn joined(&self) -> Option<&GraphExpandJoin> {
        self.joined.as_ref()
    }

    /// The number of result columns: the starting table's values, then the
    /// edge's and the second table's.
    pub fn result_width(&self) -> usize {
        self.values.len()
            + self
                .joined
                .as_ref()
                .map_or(0, |joined| joined.edge_values.len() + joined.values.len())
    }
}

impl GraphExpandJoin {
    /// A join over `edge_table`, walked in `direction`, to `node_table`.
    ///
    /// `entered_keys` join the edge to the node table it is entered from and
    /// `left_keys` to `node_table`; `edge_values` and `values` are published.
    pub fn new(
        edge_table: Arc<GraphEdgeTable>,
        direction: GraphEdgeDirection,
        edge_values: Vec<GraphPropertyValue>,
        node_table: Arc<GraphNodeTable>,
        values: Vec<GraphPropertyValue>,
        entered_keys: Vec<GraphExpandJoinKey>,
        left_keys: Vec<GraphExpandJoinKey>,
    ) -> Self {
        GraphExpandJoin {
            edge_table,
            direction,
            edge_values,
            node_table,
            values,
            entered_keys,
            left_keys,
        }
    }

    /// The edge table followed.
    pub fn edge_table(&self) -> &Arc<GraphEdgeTable> {
        &self.edge_table
    }

    /// Which way the edge is walked.
    pub fn direction(&self) -> GraphEdgeDirection {
        self.direction
    }

    /// The values published from the edge table.
    pub fn edge_values(&self) -> &[GraphPropertyValue] {
        &self.edge_values
    }

    /// The node table reached.
    pub fn node_table(&self) -> &Arc<GraphNodeTable> {
        &self.node_table
    }

    /// The values published from the node table reached.
    pub fn values(&self) -> &[GraphPropertyValue] {
        &self.values
    }

    /// The equalities joining the edge to the node table it is entered from.
    pub fn entered_keys(&self) -> &[GraphExpandJoinKey] {
        &self.entered_keys
    }

    /// The equalities joining the edge to the node table reached.
    pub fn left_keys(&self) -> &[GraphExpandJoinKey] {
        &self.left_keys
    }
}

fn assert_reads_own_columns(element: &InstalledGraphElementTable, values: &[GraphPropertyValue]) {
    let width = element.input_table().columns().len();
    for value in values {
        if let GraphPropertyValue::InputColumn(column) = value {
            assert!(
                *column < width,
                "GRAPH_EXPAND reads column {column} of element table `{}`, which publishes {width}",
                element.name(),
            );
        }
    }
}

impl PartialEq for GraphExpandCall {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.node_table, &other.node_table)
            && self.values == other.values
            && self.joined == other.joined
    }
}

impl PartialEq for GraphExpandJoin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.edge_table, &other.edge_table)
            && self.direction == other.direction
            && self.edge_values == other.edge_values
            && Arc::ptr_eq(&self.node_table, &other.node_table)
            && self.values == other.values
            && self.entered_keys == other.entered_keys
            && self.left_keys == other.left_keys
    }
}

/// One argument of a table-valued function call, as its concrete signature records it.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum ConcreteTvfArgument {
    /// An optional argument the call left out.
    Omitted,
    /// A scalar argument; `literal_value` holds the value of a constant argument.
    Scalar {
        ty: Type,
        literal_value: Option<Value>,
    },
    /// A table argument with these columns.
    Relation(Vec<Column>),
    Model,
    Connection,
    Descriptor,
}

impl ConcreteTvfArgument {
    pub(crate) fn slot_name(&self) -> &'static str {
        match self {
            Self::Omitted => "omitted",
            Self::Scalar { .. } => "scalar",
            Self::Relation(_) => "relation",
            Self::Model => "model",
            Self::Connection => "connection",
            Self::Descriptor => "descriptor",
        }
    }
}

/// The concrete signature of a table-valued function call: its argument
/// kinds and its result columns.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ConcreteTvfSignature {
    pub arguments: Vec<ConcreteTvfArgument>,
    pub result_schema: Vec<Column>,
}

/// A table argument of a table-valued function call.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct RelationArgument {
    pub scan: ScanSpine,
    /// The columns of `scan` passed to the function, in argument order.
    pub argument_column_list: Vec<ResolvedColumn>,
}

/// A `DESCRIPTOR(...)` argument of a table-valued function call.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DescriptorArgument {
    /// The columns the names resolve to, when the signature resolves them
    /// against a table argument.
    pub descriptor_column_list: Vec<ResolvedColumn>,
    pub descriptor_column_name_list: Vec<String>,
}

/// One argument of a table-valued function call.
///
/// Equality compares models and connections by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum TvfArgument {
    /// An optional argument the call left out.
    Omitted,
    Expr(Expr),
    Relation(Box<RelationArgument>),
    Model(Arc<dyn Model>),
    Connection(Arc<dyn Connection>),
    Descriptor(Box<DescriptorArgument>),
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

    /// The descriptor argument, if it is one.
    pub fn as_descriptor(&self) -> Option<&DescriptorArgument> {
        match self {
            Self::Descriptor(descriptor) => Some(descriptor),
            _ => None,
        }
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::Omitted => "omitted",
            Self::Expr(_) => "scalar",
            Self::Relation(_) => "relation",
            Self::Model(_) => "model",
            Self::Connection(_) => "connection",
            Self::Descriptor(_) => "descriptor",
        }
    }
}

/// A call of a table-valued function in `FROM`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct TvfScan {
    pub hint_list: Vec<ResolvedOption>,
    pub tvf: TableValuedFunctionIdentity,
    pub signature: ConcreteTvfSignature,
    /// The declared signature the call matched.
    pub function_call_signature: TableValuedFunctionSignature,
    pub argument_list: Vec<TvfArgument>,
    /// For each entry of `column_list`, its index in `signature.result_schema`.
    pub column_index_list: Vec<usize>,
    pub alias: Option<String>,
    pub node_source: Option<NodeSource>,
    /// How an `APPENDS` or `CHANGES` call reads change history.
    pub history_bounds: Option<HistoryBounds>,
    pub column_list: Vec<ResolvedColumn>,
}

/// What an `APPENDS` or `CHANGES` call reads change history from, and when
/// its start and end timestamps are evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct HistoryBounds {
    pub input: HistoryInput,
    pub evaluation: HistoryBoundsEvaluation,
}

labelled_enum! {
    /// The table argument of a change history function.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryInput {
        /// A base table written as `TABLE t`.
        TableArgument => "table_argument",
        /// A direct read of a base or wildcard table written another way,
        /// such as the input of a pipe `CALL`.
        TableRead => "table_read",
        /// An argument whose rows do not come straight from a base table.
        NotABaseTable => "not_a_base_table",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// When a change history function's timestamp arguments are evaluated.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryBoundsEvaluation {
        /// When the statement runs.
        AtStatementTime => "at_statement_time",
        /// In a view or table function body, each time a later statement reads it.
        Stored => "stored",
        /// Where the evaluation time is not established, such as in DML.
        Unmeasured => "unmeasured",
    }
    pub fn label(self) -> &'static str;
}
