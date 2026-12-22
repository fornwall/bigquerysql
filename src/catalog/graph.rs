use super::Table;
use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::resolved::Expr;
use crate::resolved::visit::Visitable;
use crate::types::Type;
use std::fmt;
use std::sync::Arc;

/// A property graph, as `CREATE PROPERTY GRAPH` defines it, that `GRAPH_TABLE` and graph
/// queries read.
///
/// The `find_*` lookups match names ignoring ASCII case.
pub trait PropertyGraph: std::any::Any + fmt::Debug + Send + Sync {
    /// The graph's full identifier path; never empty.
    fn name_path(&self) -> &[String];

    /// The node tables.
    fn node_tables(&self) -> &[Arc<GraphNodeTable>];

    /// The edge tables.
    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>];

    /// The labels its element tables carry.
    fn labels(&self) -> &[Arc<GraphElementLabel>];

    /// The properties its labels and element tables declare.
    fn property_declarations(&self) -> &[Arc<GraphPropertyDeclaration>];

    catalog_object_naming!("property graph");

    /// The label with this name.
    fn find_label(&self, name: &str) -> Option<Arc<GraphElementLabel>> {
        find_named(self.labels(), name, |label| label.name()).cloned()
    }

    /// The property declaration with this name.
    fn find_property_declaration(&self, name: &str) -> Option<Arc<GraphPropertyDeclaration>> {
        find_named(self.property_declarations(), name, |property| {
            property.name()
        })
        .cloned()
    }
}

catalog_object_identity!(dyn PropertyGraph);
catalog_object_identity!(GraphElementLabel);
catalog_object_identity!(GraphNodeTable);
catalog_object_identity!(GraphEdgeTable);

fn find_named<'a, T>(values: &'a [T], name: &str, key: impl Fn(&T) -> &str) -> Option<&'a T> {
    values.iter().find(|value| key(value).eq_ignore_case(name))
}

/// Whether a graph property holds a value or a measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphPropertyKind {
    /// An ordinary property with a value per element.
    Scalar,
    /// A measure property, whose value is an aggregation defined with the graph.
    Measure,
}

/// A property name and type that a property graph declares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GraphPropertyDeclaration {
    name: String,
    ty: Type,
    kind: GraphPropertyKind,
}

impl GraphPropertyDeclaration {
    /// Declares a scalar property.
    ///
    /// # Panics
    ///
    /// Panics if the name is empty.
    pub fn new(name: impl Into<String>, ty: Type) -> Self {
        Self::of_kind(name, ty, GraphPropertyKind::Scalar)
    }

    /// Declares a property of the given kind.
    ///
    /// # Panics
    ///
    /// Panics if the name is empty.
    pub fn of_kind(name: impl Into<String>, ty: Type, kind: GraphPropertyKind) -> Self {
        let name = name.into();
        assert!(!name.is_empty(), "a graph property name is never empty");
        GraphPropertyDeclaration { name, ty, kind }
    }

    /// The property name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The property's type.
    pub fn ty(&self) -> &Type {
        &self.ty
    }

    /// Whether the property is a scalar or a measure.
    pub fn kind(&self) -> GraphPropertyKind {
        self.kind
    }
}

/// A graph label and the properties it exposes.
#[derive(Debug, Clone)]
pub struct GraphElementLabel {
    name: String,
    property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
}

impl GraphElementLabel {
    /// Creates a label exposing the given property declarations.
    ///
    /// # Panics
    ///
    /// Panics if the name is empty or two declarations share a name.
    pub fn new(
        name: impl Into<String>,
        property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
    ) -> Self {
        let name = name.into();
        assert!(!name.is_empty(), "a graph label name is never empty");
        assert_unique_names(
            &property_declarations,
            |property| property.name(),
            "a graph label exposes a property declaration twice",
        );
        GraphElementLabel {
            name,
            property_declarations,
        }
    }

    /// The label name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The properties the label exposes.
    pub fn property_declarations(&self) -> &[Arc<GraphPropertyDeclaration>] {
        &self.property_declarations
    }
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
#[derive(Debug, Clone)]
pub struct GraphPropertyDefinition {
    declaration: Arc<GraphPropertyDeclaration>,
    value: GraphPropertyValue,
}

impl GraphPropertyDefinition {
    /// Defines the property as the input table's column at `input_column`.
    pub fn from_input_column(
        declaration: Arc<GraphPropertyDeclaration>,
        input_column: usize,
    ) -> Self {
        GraphPropertyDefinition {
            declaration,
            value: GraphPropertyValue::InputColumn(input_column),
        }
    }

    /// Defines the property as an expression over input table columns, referenced by index.
    pub fn from_expression(declaration: Arc<GraphPropertyDeclaration>, expr: Expr) -> Self {
        GraphPropertyDefinition {
            declaration,
            value: GraphPropertyValue::Expression(expr),
        }
    }

    /// The property being defined.
    pub fn declaration(&self) -> &Arc<GraphPropertyDeclaration> {
        &self.declaration
    }

    /// How the property's value is computed.
    pub fn value(&self) -> &GraphPropertyValue {
        &self.value
    }
}

/// What node and edge tables share: an input table, its key, labels and property definitions.
#[derive(Debug, Clone)]
pub struct GraphElementTable {
    name: String,
    property_graph_name_path: Vec<String>,
    input_table: Arc<dyn Table>,
    key_columns: Vec<usize>,
    labels: Vec<Arc<GraphElementLabel>>,
    property_definitions: Vec<GraphPropertyDefinition>,
}

impl GraphElementTable {
    /// Creates an element table of the graph at `property_graph_name_path`, keyed by the
    /// input table's columns at `key_columns`.
    ///
    /// # Panics
    ///
    /// Panics if a name or the graph path is empty, the key is empty, repeats a column or
    /// indexes outside the input table, labels or property definitions repeat a name, a
    /// definition's type disagrees with its input column or expression, or a label exposes a
    /// property the table does not define.
    pub fn new(
        name: impl Into<String>,
        property_graph_name_path: impl IntoIterator<Item = impl Into<String>>,
        input_table: Arc<dyn Table>,
        key_columns: Vec<usize>,
        labels: Vec<Arc<GraphElementLabel>>,
        property_definitions: Vec<GraphPropertyDefinition>,
    ) -> Self {
        let name = name.into();
        let property_graph_name_path = super::name_path(
            property_graph_name_path,
            "a graph element table's property graph",
        );
        assert!(
            !name.is_empty(),
            "a graph element table name is never empty"
        );
        validate_indices(
            &key_columns,
            input_table.columns().len(),
            "graph element key",
        );
        assert_unique_names(
            &labels,
            |label| label.name(),
            "a graph element table exposes a label twice",
        );
        assert_unique_names(
            &property_definitions,
            |definition| definition.declaration.name(),
            "a graph element table defines a property twice",
        );
        for GraphPropertyDefinition { declaration, value } in &property_definitions {
            let (property, ty) = (declaration.name(), declaration.ty());
            let input_column = |index: usize| {
                input_table.columns().get(index).unwrap_or_else(|| {
                    panic!("graph property `{property}` reads missing input column {index}")
                })
            };
            match value {
                GraphPropertyValue::InputColumn(index) => {
                    let column = input_column(*index);
                    assert_eq!(
                        column.ty(),
                        ty,
                        "graph property `{property}` has type {ty:?}, but input column `{}` has \
                         type {:?}",
                        column.name(),
                        column.ty(),
                    );
                }
                GraphPropertyValue::Expression(expr) => {
                    let mut referenced = Vec::new();
                    for node in expr.descendants() {
                        node.referenced_columns(&mut referenced);
                    }
                    for column in referenced {
                        let input = input_column(column.id);
                        assert_eq!(
                            input.ty(),
                            &column.ty,
                            "graph property `{property}` reads input column `{}` as {:?}, but that \
                             column has type {:?}",
                            input.name(),
                            column.ty,
                            input.ty(),
                        );
                    }
                    assert_eq!(
                        expr.ty(),
                        ty,
                        "graph property `{property}` has type {ty:?}, but its expression has type \
                         {:?}",
                        expr.ty(),
                    );
                }
            }
        }
        for label in &labels {
            for declaration in label.property_declarations() {
                assert!(
                    property_definitions
                        .iter()
                        .any(|definition| Arc::ptr_eq(&definition.declaration, declaration)),
                    "label `{}` exposes property `{}` without a definition on element table \
                     `{name}`",
                    label.name(),
                    declaration.name(),
                );
            }
        }
        GraphElementTable {
            name,
            property_graph_name_path,
            input_table,
            key_columns,
            labels,
            property_definitions,
        }
    }

    /// The element table's name within its graph.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The owning graph's name path.
    pub fn property_graph_name_path(&self) -> &[String] {
        &self.property_graph_name_path
    }

    /// The graph's name path and the element table's name, joined with dots.
    pub fn full_name(&self) -> String {
        format!("{}.{}", self.property_graph_name_path.join("."), self.name)
    }

    /// The table whose rows are the elements.
    pub fn input_table(&self) -> &Arc<dyn Table> {
        &self.input_table
    }

    /// The input table column indexes that identify an element.
    pub fn key_columns(&self) -> &[usize] {
        &self.key_columns
    }

    /// The labels the elements carry.
    pub fn labels(&self) -> &[Arc<GraphElementLabel>] {
        &self.labels
    }

    /// The properties the element table defines.
    pub fn property_definitions(&self) -> &[GraphPropertyDefinition] {
        &self.property_definitions
    }

    /// The definition of the property with this name, ignoring ASCII case.
    pub fn find_property_definition(&self, name: &str) -> Option<&GraphPropertyDefinition> {
        find_named(&self.property_definitions, name, |definition| {
            definition.declaration.name()
        })
    }
}

/// A node table of a property graph.
#[derive(Debug, Clone)]
pub struct GraphNodeTable {
    element: GraphElementTable,
}

impl GraphNodeTable {
    /// Makes the element table a node table.
    pub fn new(element: GraphElementTable) -> Self {
        GraphNodeTable { element }
    }

    /// The node table's input table, key, labels and properties.
    pub fn element(&self) -> &GraphElementTable {
        &self.element
    }

    /// The node table's name within its graph.
    pub fn name(&self) -> &str {
        self.element.name()
    }
}

/// One endpoint of an edge table: the node table it connects to and the columns that join
/// them.
#[derive(Debug, Clone)]
pub struct GraphNodeTableReference {
    node_table: Arc<GraphNodeTable>,
    edge_columns: Vec<usize>,
    node_columns: Vec<usize>,
}

impl GraphNodeTableReference {
    /// Joins the edge input table's `edge_columns` to the node input table's
    /// `node_columns`, pairwise.
    ///
    /// # Panics
    ///
    /// Panics if the lists are empty or differ in length, or `node_columns` repeats a column
    /// or indexes outside the node's input table.
    pub fn new(
        node_table: Arc<GraphNodeTable>,
        edge_columns: Vec<usize>,
        node_columns: Vec<usize>,
    ) -> Self {
        assert!(
            !edge_columns.is_empty() && edge_columns.len() == node_columns.len(),
            "a graph edge endpoint maps one or more equally sized column lists"
        );
        validate_indices(
            &node_columns,
            node_table.element.input_table.columns().len(),
            "graph endpoint node columns",
        );
        GraphNodeTableReference {
            node_table,
            edge_columns,
            node_columns,
        }
    }

    /// The node table at this endpoint.
    pub fn node_table(&self) -> &Arc<GraphNodeTable> {
        &self.node_table
    }

    /// The edge input table's join columns.
    pub fn edge_columns(&self) -> &[usize] {
        &self.edge_columns
    }

    /// The node input table's join columns, paired with [`edge_columns`](Self::edge_columns).
    pub fn node_columns(&self) -> &[usize] {
        &self.node_columns
    }
}

/// An edge table of a property graph, connecting a source node table to a destination.
#[derive(Debug, Clone)]
pub struct GraphEdgeTable {
    element: GraphElementTable,
    source: GraphNodeTableReference,
    destination: GraphNodeTableReference,
}

impl GraphEdgeTable {
    /// Makes the element table an edge table between the two endpoints.
    ///
    /// # Panics
    ///
    /// Panics if an endpoint's edge columns are empty, repeat a column or index outside the
    /// element's input table.
    pub fn new(
        element: GraphElementTable,
        source: GraphNodeTableReference,
        destination: GraphNodeTableReference,
    ) -> Self {
        let column_count = element.input_table.columns().len();
        validate_indices(
            source.edge_columns(),
            column_count,
            "graph source endpoint edge columns",
        );
        validate_indices(
            destination.edge_columns(),
            column_count,
            "graph destination endpoint edge columns",
        );
        GraphEdgeTable {
            element,
            source,
            destination,
        }
    }

    /// The edge table's input table, key, labels and properties.
    pub fn element(&self) -> &GraphElementTable {
        &self.element
    }

    /// The edge table's name within its graph.
    pub fn name(&self) -> &str {
        self.element.name()
    }

    /// The endpoint edges leave.
    pub fn source(&self) -> &GraphNodeTableReference {
        &self.source
    }

    /// The endpoint edges reach.
    pub fn destination(&self) -> &GraphNodeTableReference {
        &self.destination
    }
}

/// An in-memory [`PropertyGraph`].
#[derive(Debug, Clone)]
pub struct SimplePropertyGraph {
    name_path: Vec<String>,
    node_tables: Vec<Arc<GraphNodeTable>>,
    edge_tables: Vec<Arc<GraphEdgeTable>>,
    labels: Vec<Arc<GraphElementLabel>>,
    property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
}

impl SimplePropertyGraph {
    /// Creates a graph with no element tables, labels or properties.
    ///
    /// # Panics
    ///
    /// Panics if the name path is empty.
    pub fn new(name_path: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::with_schema(name_path, Vec::new(), Vec::new(), Vec::new(), Vec::new())
    }

    /// Creates a graph from its schema. Labels and tables refer to declarations, labels and
    /// node tables by `Arc`, and each must be the same `Arc` passed here, not an equal copy.
    ///
    /// # Panics
    ///
    /// Panics if the name path is empty; if declarations, labels, or node and edge tables
    /// together repeat a name; if an element table belongs to another graph path; or if a
    /// part references a declaration, label or node table the graph does not own.
    pub fn with_schema(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        property_declarations: Vec<Arc<GraphPropertyDeclaration>>,
        labels: Vec<Arc<GraphElementLabel>>,
        node_tables: Vec<Arc<GraphNodeTable>>,
        edge_tables: Vec<Arc<GraphEdgeTable>>,
    ) -> Self {
        let name_path = super::name_path(name_path, "a property graph's");
        assert_unique_names(
            &property_declarations,
            |property| property.name(),
            "a property graph owns a property declaration name twice",
        );
        assert_unique_names(
            &labels,
            |label| label.name(),
            "a property graph owns a label name twice",
        );
        for node in &node_tables {
            assert_eq!(
                node.element.property_graph_name_path,
                name_path,
                "node table `{}` belongs to another property graph",
                node.name(),
            );
        }
        for edge in &edge_tables {
            assert_eq!(
                edge.element.property_graph_name_path,
                name_path,
                "edge table `{}` belongs to another property graph",
                edge.name(),
            );
            for endpoint in [&edge.source, &edge.destination] {
                assert!(
                    node_tables
                        .iter()
                        .any(|node| Arc::ptr_eq(node, &endpoint.node_table)),
                    "edge table `{}` references a node table not owned by this graph",
                    edge.name(),
                );
            }
        }
        let mut element_names: Vec<&str> = node_tables.iter().map(|table| table.name()).collect();
        element_names.extend(edge_tables.iter().map(|table| table.name()));
        assert_unique_names(
            &element_names,
            |name| name,
            "node and edge tables share one graph-local name namespace",
        );
        for label in &labels {
            for declaration in label.property_declarations() {
                assert!(
                    property_declarations
                        .iter()
                        .any(|owned| Arc::ptr_eq(owned, declaration)),
                    "label `{}` references a property declaration not owned by this graph",
                    label.name(),
                );
            }
        }
        for element in node_tables
            .iter()
            .map(|node| &node.element)
            .chain(edge_tables.iter().map(|edge| &edge.element))
        {
            for label in &element.labels {
                assert!(
                    labels.iter().any(|owned| Arc::ptr_eq(owned, label)),
                    "element table `{}` references a label not owned by this graph",
                    element.name,
                );
            }
            for definition in &element.property_definitions {
                assert!(
                    property_declarations
                        .iter()
                        .any(|owned| Arc::ptr_eq(owned, &definition.declaration)),
                    "element table `{}` references a property declaration not owned by this graph",
                    element.name,
                );
            }
        }
        SimplePropertyGraph {
            name_path,
            node_tables,
            edge_tables,
            labels,
            property_declarations,
        }
    }
}

impl PropertyGraph for SimplePropertyGraph {
    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn node_tables(&self) -> &[Arc<GraphNodeTable>] {
        &self.node_tables
    }

    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>] {
        &self.edge_tables
    }

    fn labels(&self) -> &[Arc<GraphElementLabel>] {
        &self.labels
    }

    fn property_declarations(&self) -> &[Arc<GraphPropertyDeclaration>] {
        &self.property_declarations
    }
}

fn validate_indices(indices: &[usize], upper: usize, what: &str) {
    assert!(!indices.is_empty(), "{what} is never empty");
    assert!(
        indices.iter().all(|&index| index < upper),
        "{what} contains an out-of-range column"
    );
    assert!(
        indices
            .iter()
            .enumerate()
            .all(|(at, index)| !indices[..at].contains(index)),
        "{what} contains a column twice"
    );
}

fn assert_unique_names<T>(values: &[T], name: impl Fn(&T) -> &str, message: &str) {
    let mut seen = NameSet::default();
    for value in values {
        assert!(seen.insert(name(value)), "{message}: `{}`", name(value));
    }
}
