use std::sync::Arc;

use crate::catalog::{
    Column, Connection, GraphEdgeTable, GraphNodeTable, GraphPropertyValue,
    InstalledGraphElementTable, InstalledGraphNodeTableReference, Model, TableValuedFunction,
    TableValuedFunctionSignature,
};
use crate::types::Type;

use super::{Expr, NodeSource, ResolvedColumn, ResolvedOption, ScanSpine, Value};
use crate::labelled_enum::labelled_enum;

#[derive(Debug, Clone)]
pub enum TableValuedFunctionIdentity {
    Builtin(super::BuiltinTableValuedFunction),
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

#[derive(Debug, Clone)]
pub struct GraphExpandCall {
    node_table: Arc<GraphNodeTable>,
    values: Vec<GraphPropertyValue>,
    joined: Option<GraphExpandJoin>,
}

/// Which way an expansion walks an edge: a reversed edge is entered at its
/// destination node table and left at its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphEdgeDirection {
    Forward,
    Reverse,
}

impl GraphEdgeDirection {
    pub fn entered(self, edge: &GraphEdgeTable) -> &InstalledGraphNodeTableReference {
        match self {
            Self::Forward => edge.source(),
            Self::Reverse => edge.destination(),
        }
    }

    pub fn left(self, edge: &GraphEdgeTable) -> &InstalledGraphNodeTableReference {
        match self {
            Self::Forward => edge.destination(),
            Self::Reverse => edge.source(),
        }
    }
}

/// One equality of a join: a value of a node table against a value of the edge.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphExpandJoinKey {
    pub node: GraphPropertyValue,
    pub edge: GraphPropertyValue,
}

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

    pub fn node_table(&self) -> &Arc<GraphNodeTable> {
        &self.node_table
    }

    pub fn values(&self) -> &[GraphPropertyValue] {
        &self.values
    }

    pub fn joined(&self) -> Option<&GraphExpandJoin> {
        self.joined.as_ref()
    }

    pub fn result_width(&self) -> usize {
        self.values.len()
            + self
                .joined
                .as_ref()
                .map_or(0, |joined| joined.edge_values.len() + joined.values.len())
    }
}

impl GraphExpandJoin {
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

    pub fn edge_table(&self) -> &Arc<GraphEdgeTable> {
        &self.edge_table
    }

    pub fn direction(&self) -> GraphEdgeDirection {
        self.direction
    }

    pub fn edge_values(&self) -> &[GraphPropertyValue] {
        &self.edge_values
    }

    pub fn node_table(&self) -> &Arc<GraphNodeTable> {
        &self.node_table
    }

    pub fn values(&self) -> &[GraphPropertyValue] {
        &self.values
    }

    pub fn entered_keys(&self) -> &[GraphExpandJoinKey] {
        &self.entered_keys
    }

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

#[derive(Debug, Clone, PartialEq)]
pub enum ConcreteTvfArgument {
    Omitted,
    Scalar {
        ty: Type,
        literal_value: Option<Value>,
    },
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

#[derive(Debug, Clone, PartialEq)]
pub struct ConcreteTvfSignature {
    pub arguments: Vec<ConcreteTvfArgument>,
    pub result_schema: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelationArgument {
    pub scan: ScanSpine,
    pub argument_column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DescriptorArgument {
    pub descriptor_column_list: Vec<ResolvedColumn>,
    pub descriptor_column_name_list: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TvfArgument {
    Omitted,
    Expr(Expr),
    Relation(Box<RelationArgument>),
    Model(Arc<dyn Model>),
    Connection(Arc<dyn Connection>),
    Descriptor(Box<DescriptorArgument>),
}

impl TvfArgument {
    pub fn as_expr(&self) -> Option<&Expr> {
        match self {
            Self::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    pub fn as_relation(&self) -> Option<&RelationArgument> {
        match self {
            Self::Relation(relation) => Some(relation),
            _ => None,
        }
    }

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

#[derive(Debug, Clone, PartialEq)]
pub struct TvfScan {
    pub hint_list: Vec<ResolvedOption>,
    pub tvf: TableValuedFunctionIdentity,
    pub signature: ConcreteTvfSignature,
    pub function_call_signature: TableValuedFunctionSignature,
    pub argument_list: Vec<TvfArgument>,
    pub column_index_list: Vec<usize>,
    pub alias: Option<String>,
    pub node_source: Option<NodeSource>,
    pub history_bounds: Option<HistoryBounds>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryBounds {
    pub input: HistoryInput,
    pub evaluation: HistoryBoundsEvaluation,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryInput {
        TableArgument => "table_argument",
        TableRead => "table_read",
        NotABaseTable => "not_a_base_table",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryBoundsEvaluation {
        AtStatementTime => "at_statement_time",
        Stored => "stored",
        Unmeasured => "unmeasured",
    }
    pub fn label(self) -> &'static str;
}
