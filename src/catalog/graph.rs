use super::Table;
use crate::ascii::EqIgnoreCase as _;
use crate::resolved::Expr;
use crate::types::Type;
use std::sync::Arc;

/// A property graph, as `CREATE PROPERTY GRAPH` defines it, that `GRAPH_TABLE` and graph
/// queries read.
///
/// Its parts refer to each other by `Arc`: a label, property or node table that one of them
/// names is the same `Arc` as in the lists here, not an equal copy. Names are unique in their
/// list ignoring ASCII case, and node and edge tables share one namespace.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropertyGraph {
    /// The full identifier path; never empty.
    pub name_path: Vec<String>,
    /// The node tables.
    pub node_tables: Vec<Arc<GraphElementTable>>,
    /// The edge tables.
    pub edge_tables: Vec<Arc<GraphEdgeTable>>,
    /// The labels its element tables carry.
    pub labels: Vec<Arc<GraphElementLabel>>,
    /// The properties its labels and element tables declare.
    pub property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
}

impl PropertyGraph {
    /// A graph with no element tables, labels or properties.
    pub fn new(name_path: impl IntoIterator<Item = impl Into<String>>) -> Self {
        PropertyGraph {
            name_path: name_path.into_iter().map(Into::into).collect(),
            ..PropertyGraph::default()
        }
    }

    /// The name path joined with dots.
    pub fn full_name(&self) -> String {
        self.name_path.join(".")
    }

    pub(crate) fn label(&self, name: &str) -> Option<&Arc<GraphElementLabel>> {
        self.labels
            .iter()
            .find(|label| label.name.eq_ignore_case(name))
    }

    pub(crate) fn property_declaration(
        &self,
        name: &str,
    ) -> Option<&Arc<GraphPropertyDeclaration>> {
        self.property_declarations
            .iter()
            .find(|property| property.name.eq_ignore_case(name))
    }
}

/// A property name and type that a property graph declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphPropertyDeclaration {
    /// The property name.
    pub name: String,
    /// The property's type.
    pub ty: Type,
    /// Whether the property is a measure, an aggregation defined with the graph.
    pub is_measure: bool,
}

/// A graph label and the properties it exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphElementLabel {
    /// The label name.
    pub name: String,
    /// The properties the label exposes, which each element table with the label defines.
    pub property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
}

/// How an element table computes a property from its input table's row.
#[derive(Debug, Clone, PartialEq)]
pub enum GraphPropertyValue {
    /// The input table's column at this index.
    InputColumn(usize),
    /// An expression whose column references use input table column indexes as their ids.
    Expression(Expr),
}

/// A property declaration bound to its value on one element table.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphPropertyDefinition {
    /// The property being defined.
    pub declaration: Arc<GraphPropertyDeclaration>,
    /// How the property's value, of the declared type, is computed.
    pub value: GraphPropertyValue,
}

/// A node table of a property graph, or what an edge table shares with one: an input table,
/// its key, labels and property definitions.
#[derive(Debug, Clone)]
pub struct GraphElementTable {
    /// The element table's name within its graph.
    pub name: String,
    /// The owning graph's name path.
    pub property_graph_name_path: Vec<String>,
    /// The table whose rows are the elements.
    pub input_table: Arc<dyn Table>,
    /// The indexes of the input table's columns that identify an element.
    pub key_columns: Vec<usize>,
    /// The labels the elements carry.
    pub labels: Vec<Arc<GraphElementLabel>>,
    /// The properties the element table defines.
    pub property_definitions: Vec<GraphPropertyDefinition>,
}

/// Element tables are equal when they are the same object.
impl PartialEq for GraphElementTable {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl GraphElementTable {
    /// The graph's name path and the element table's name, joined with dots.
    pub fn full_name(&self) -> String {
        format!("{}.{}", self.property_graph_name_path.join("."), self.name)
    }
}

/// One endpoint of an edge table: the node table it connects to and the columns that join
/// them, pairwise.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphNodeTableReference {
    /// The node table at this endpoint.
    pub node_table: Arc<GraphElementTable>,
    /// The indexes of the edge input table's join columns.
    pub edge_columns: Vec<usize>,
    /// The indexes of the node input table's join columns.
    pub node_columns: Vec<usize>,
}

/// An edge table of a property graph, connecting a source node table to a destination.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphEdgeTable {
    /// The edge table's input table, key, labels and properties.
    pub element: GraphElementTable,
    /// The endpoint edges leave.
    pub source: GraphNodeTableReference,
    /// The endpoint edges reach.
    pub destination: GraphNodeTableReference,
}
