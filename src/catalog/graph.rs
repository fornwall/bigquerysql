use super::Table;
use crate::ascii::NameSet;
use crate::resolved::Expr;
use crate::resolved::visit::Visitable;
use crate::types::Type;
use std::fmt;
use std::sync::Arc;

/// A property graph, as `CREATE PROPERTY GRAPH` defines it, that `GRAPH_TABLE` and graph
/// queries read.
///
/// The `find_*` lookups match names ignoring ASCII case.
pub trait PropertyGraph: fmt::Debug + Send + Sync {
    /// Exposes the concrete implementation for caller-side downcasting.
    fn as_any(&self) -> &dyn std::any::Any;

    /// The graph's full identifier path; never empty.
    fn name_path(&self) -> &[String];

    /// The node tables.
    fn node_tables(&self) -> &[Arc<GraphNodeTable>];

    /// The edge tables.
    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>];

    /// The labels its element tables carry.
    fn labels(&self) -> &[Arc<InstalledGraphElementLabel>];

    /// The properties its labels and element tables declare.
    fn property_declarations(&self) -> &[Arc<InstalledGraphPropertyDeclaration>];

    catalog_object_naming!("property graph");

    /// The node table with this name.
    fn find_node_table(&self, name: &str) -> Option<Arc<GraphNodeTable>> {
        find_named(self.node_tables(), name, |table| table.name()).cloned()
    }

    /// The edge table with this name.
    fn find_edge_table(&self, name: &str) -> Option<Arc<GraphEdgeTable>> {
        find_named(self.edge_tables(), name, |table| table.name()).cloned()
    }

    /// The label with this name.
    fn find_label(&self, name: &str) -> Option<Arc<InstalledGraphElementLabel>> {
        find_named(self.labels(), name, |label| label.name()).cloned()
    }

    /// The error message analysis reports when a label expression names a label the graph
    /// does not have.
    fn label_not_found(&self, name: &str) -> String;

    /// The property declaration with this name.
    fn find_property_declaration(
        &self,
        name: &str,
    ) -> Option<Arc<InstalledGraphPropertyDeclaration>> {
        find_named(self.property_declarations(), name, |property| {
            property.name()
        })
        .cloned()
    }
}

fn find_named<'a, T>(values: &'a [T], name: &str, key: impl Fn(&T) -> &str) -> Option<&'a T> {
    values
        .iter()
        .find(|value| key(value).eq_ignore_ascii_case(name))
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
pub struct InstalledGraphPropertyDeclaration {
    name: String,
    ty: Type,
    kind: GraphPropertyKind,
}

impl InstalledGraphPropertyDeclaration {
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
        InstalledGraphPropertyDeclaration { name, ty, kind }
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
pub struct InstalledGraphElementLabel {
    name: String,
    property_declarations: Vec<Arc<InstalledGraphPropertyDeclaration>>,
}

impl InstalledGraphElementLabel {
    /// Creates a label exposing the given property declarations.
    ///
    /// # Panics
    ///
    /// Panics if the name is empty or two declarations share a name.
    pub fn new(
        name: impl Into<String>,
        property_declarations: Vec<Arc<InstalledGraphPropertyDeclaration>>,
    ) -> Self {
        let name = name.into();
        assert!(!name.is_empty(), "a graph label name is never empty");
        assert_unique_names(
            &property_declarations,
            |property| property.name(),
            "a graph label exposes a property declaration twice",
        );
        InstalledGraphElementLabel {
            name,
            property_declarations,
        }
    }

    /// The label name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The properties the label exposes.
    pub fn property_declarations(&self) -> &[Arc<InstalledGraphPropertyDeclaration>] {
        &self.property_declarations
    }
}

/// How an element table computes a property from its input table's row.
#[derive(Debug, Clone, PartialEq)]
pub enum GraphPropertyValue {
    /// The input table's column at this index.
    InputColumn(usize),
    /// An expression whose column references use input table column indexes as their ids.
    ExpressionOverInputColumnOffsets(Expr),
}

/// A property declaration bound to its value on one element table.
#[derive(Debug, Clone)]
pub struct InstalledGraphPropertyDefinition {
    declaration: Arc<InstalledGraphPropertyDeclaration>,
    value: GraphPropertyValue,
}

impl InstalledGraphPropertyDefinition {
    /// Defines the property as the input table's column at `input_column`.
    pub fn from_input_column(
        declaration: Arc<InstalledGraphPropertyDeclaration>,
        input_column: usize,
    ) -> Self {
        InstalledGraphPropertyDefinition {
            declaration,
            value: GraphPropertyValue::InputColumn(input_column),
        }
    }

    /// Defines the property as an expression over input table columns, referenced by index.
    pub fn from_expression(
        declaration: Arc<InstalledGraphPropertyDeclaration>,
        expr: Expr,
    ) -> Self {
        InstalledGraphPropertyDefinition {
            declaration,
            value: GraphPropertyValue::ExpressionOverInputColumnOffsets(expr),
        }
    }

    /// The property being defined.
    pub fn declaration(&self) -> &Arc<InstalledGraphPropertyDeclaration> {
        &self.declaration
    }

    /// How the property's value is computed.
    pub fn value(&self) -> &GraphPropertyValue {
        &self.value
    }
}

/// What node and edge tables share: an input table, its key, labels and property definitions.
#[derive(Debug, Clone)]
pub struct InstalledGraphElementTable {
    name: String,
    property_graph_name_path: Vec<String>,
    input_table: Arc<dyn Table>,
    key_columns: Vec<usize>,
    labels: Vec<Arc<InstalledGraphElementLabel>>,
    property_definitions: Vec<InstalledGraphPropertyDefinition>,
}

impl InstalledGraphElementTable {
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
        labels: Vec<Arc<InstalledGraphElementLabel>>,
        property_definitions: Vec<InstalledGraphPropertyDefinition>,
    ) -> Self {
        let name = name.into();
        let property_graph_name_path: Vec<String> = property_graph_name_path
            .into_iter()
            .map(Into::into)
            .collect();
        assert!(
            !name.is_empty(),
            "a graph element table name is never empty"
        );
        assert!(
            !property_graph_name_path.is_empty(),
            "a graph element table's graph path is never empty"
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
        for definition in &property_definitions {
            match &definition.value {
                GraphPropertyValue::InputColumn(input_column) => {
                    let column = input_table
                        .columns()
                        .get(*input_column)
                        .expect("graph property input column is in range");
                    assert_eq!(
                        column.ty(),
                        definition.declaration.ty(),
                        "graph property `{}` has type {:?}, but input column `{}` has type {:?}",
                        definition.declaration.name(),
                        definition.declaration.ty(),
                        column.name(),
                        column.ty(),
                    );
                }
                GraphPropertyValue::ExpressionOverInputColumnOffsets(expr) => {
                    let mut referenced = Vec::new();
                    for node in expr.descendants() {
                        node.referenced_columns(&mut referenced);
                    }
                    for column in referenced {
                        let input = input_table.columns().get(column.id).unwrap_or_else(|| {
                            panic!(
                                "graph property `{}` reads column {} of an input table that has \
                                 {}: an expression definition is held in the input table's own \
                                 column offsets, and the ids the CREATE statement resolved are \
                                 positions in its pruned scan, so whoever assembles one \
                                 renumbers them",
                                definition.declaration.name(),
                                column.id,
                                input_table.columns().len(),
                            )
                        });
                        assert_eq!(
                            input.ty(),
                            &column.ty,
                            "graph property `{}` reads input column `{}` as {:?}, but that \
                             column has type {:?}",
                            definition.declaration.name(),
                            input.name(),
                            column.ty,
                            input.ty(),
                        );
                    }
                    assert_eq!(
                        expr.ty(),
                        definition.declaration.ty(),
                        "graph property `{}` has type {:?}, but its expression has type {:?}",
                        definition.declaration.name(),
                        definition.declaration.ty(),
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
        InstalledGraphElementTable {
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
    pub fn labels(&self) -> &[Arc<InstalledGraphElementLabel>] {
        &self.labels
    }

    /// The properties the element table defines.
    pub fn property_definitions(&self) -> &[InstalledGraphPropertyDefinition] {
        &self.property_definitions
    }

    /// The definition of the property with this name, ignoring ASCII case.
    pub fn find_property_definition(
        &self,
        name: &str,
    ) -> Option<&InstalledGraphPropertyDefinition> {
        find_named(&self.property_definitions, name, |definition| {
            definition.declaration.name()
        })
    }
}

/// A node table of a property graph.
#[derive(Debug, Clone)]
pub struct GraphNodeTable {
    element: InstalledGraphElementTable,
}

impl GraphNodeTable {
    /// Makes the element table a node table.
    pub fn new(element: InstalledGraphElementTable) -> Self {
        GraphNodeTable { element }
    }

    /// The node table's input table, key, labels and properties.
    pub fn element(&self) -> &InstalledGraphElementTable {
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
pub struct InstalledGraphNodeTableReference {
    node_table: Arc<GraphNodeTable>,
    edge_columns: Vec<usize>,
    node_columns: Vec<usize>,
}

impl InstalledGraphNodeTableReference {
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
        InstalledGraphNodeTableReference {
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
    element: InstalledGraphElementTable,
    source: InstalledGraphNodeTableReference,
    destination: InstalledGraphNodeTableReference,
}

impl GraphEdgeTable {
    /// Makes the element table an edge table between the two endpoints.
    ///
    /// # Panics
    ///
    /// Panics if an endpoint's edge columns are empty, repeat a column or index outside the
    /// element's input table.
    pub fn new(
        element: InstalledGraphElementTable,
        source: InstalledGraphNodeTableReference,
        destination: InstalledGraphNodeTableReference,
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
    pub fn element(&self) -> &InstalledGraphElementTable {
        &self.element
    }

    /// The edge table's name within its graph.
    pub fn name(&self) -> &str {
        self.element.name()
    }

    /// The endpoint edges leave.
    pub fn source(&self) -> &InstalledGraphNodeTableReference {
        &self.source
    }

    /// The endpoint edges reach.
    pub fn destination(&self) -> &InstalledGraphNodeTableReference {
        &self.destination
    }
}

/// An in-memory [`PropertyGraph`].
#[derive(Debug, Clone)]
pub struct SimplePropertyGraph {
    name_path: Vec<String>,
    node_tables: Vec<Arc<GraphNodeTable>>,
    edge_tables: Vec<Arc<GraphEdgeTable>>,
    labels: Vec<Arc<InstalledGraphElementLabel>>,
    property_declarations: Vec<Arc<InstalledGraphPropertyDeclaration>>,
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

    /// Creates a graph from its schema. The graph owns every declaration, label and node
    /// table its parts reference, compared by handle identity.
    ///
    /// # Panics
    ///
    /// Panics if the name path is empty; if declarations, labels, or node and edge tables
    /// together repeat a name; if an element table belongs to another graph path; or if a
    /// part references a declaration, label or node table the graph does not own.
    pub fn with_schema(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        property_declarations: Vec<Arc<InstalledGraphPropertyDeclaration>>,
        labels: Vec<Arc<InstalledGraphElementLabel>>,
        node_tables: Vec<Arc<GraphNodeTable>>,
        edge_tables: Vec<Arc<GraphEdgeTable>>,
    ) -> Self {
        let name_path: Vec<String> = name_path.into_iter().map(Into::into).collect();
        assert!(
            !name_path.is_empty(),
            "a property graph's name path is never empty"
        );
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
        assert_unique_names(
            &node_tables,
            |table| table.name(),
            "a property graph owns a node table name twice",
        );
        assert_unique_names(
            &edge_tables,
            |table| table.name(),
            "a property graph owns an edge table name twice",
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
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn node_tables(&self) -> &[Arc<GraphNodeTable>] {
        &self.node_tables
    }

    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>] {
        &self.edge_tables
    }

    fn labels(&self) -> &[Arc<InstalledGraphElementLabel>] {
        &self.labels
    }

    fn property_declarations(&self) -> &[Arc<InstalledGraphPropertyDeclaration>] {
        &self.property_declarations
    }

    fn label_not_found(&self, name: &str) -> String {
        format!("Label '{name}' not found.")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Column, SimpleTable};

    struct Fixture {
        graph: SimplePropertyGraph,
        person: Arc<GraphNodeTable>,
        knows: Arc<GraphEdgeTable>,
        person_label: Arc<InstalledGraphElementLabel>,
        id: Arc<InstalledGraphPropertyDeclaration>,
    }

    fn table(name: &str, columns: Vec<(&str, Type)>) -> Arc<dyn Table> {
        Arc::new(SimpleTable::new(
            name,
            columns
                .into_iter()
                .map(|(name, ty)| Column::new(name, ty))
                .collect(),
        ))
    }

    fn fixture() -> Fixture {
        let id = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
        let name = Arc::new(InstalledGraphPropertyDeclaration::new("name", Type::String));
        let since = Arc::new(InstalledGraphPropertyDeclaration::new("since", Type::Date));

        let person_label = Arc::new(InstalledGraphElementLabel::new(
            "Person",
            vec![Arc::clone(&id), Arc::clone(&name)],
        ));
        let knows_label = Arc::new(InstalledGraphElementLabel::new(
            "Knows",
            vec![Arc::clone(&since)],
        ));

        let person = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
            "PersonTable",
            ["catalog", "social"],
            table(
                "people",
                vec![("person_id", Type::Int64), ("display_name", Type::String)],
            ),
            vec![0],
            vec![Arc::clone(&person_label)],
            vec![
                InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&id), 0),
                InstalledGraphPropertyDefinition::from_input_column(Arc::clone(&name), 1),
            ],
        )));
        let knows = Arc::new(GraphEdgeTable::new(
            InstalledGraphElementTable::new(
                "KnowsTable",
                ["catalog", "social"],
                table(
                    "knows",
                    vec![
                        ("source_id", Type::Int64),
                        ("destination_id", Type::Int64),
                        ("since", Type::Date),
                    ],
                ),
                vec![0, 1],
                vec![Arc::clone(&knows_label)],
                vec![InstalledGraphPropertyDefinition::from_input_column(
                    Arc::clone(&since),
                    2,
                )],
            ),
            InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![0], vec![0]),
            InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![1], vec![0]),
        ));

        let graph = SimplePropertyGraph::with_schema(
            ["catalog", "social"],
            vec![Arc::clone(&id), name, since],
            vec![Arc::clone(&person_label), knows_label],
            vec![Arc::clone(&person)],
            vec![Arc::clone(&knows)],
        );
        Fixture {
            graph,
            person,
            knows,
            person_label,
            id,
        }
    }

    #[test]
    fn static_graph_schema_preserves_owned_handle_identity_and_mappings() {
        let fixture = fixture();
        assert_eq!(fixture.graph.full_name(), "catalog.social");

        let found_person = fixture
            .graph
            .find_node_table("persontable")
            .expect("node lookup is graph-local and case-insensitive");
        assert!(Arc::ptr_eq(&found_person, &fixture.person));
        let found_edge = fixture
            .graph
            .find_edge_table("KNOWSTABLE")
            .expect("edge lookup is graph-local and case-insensitive");
        assert!(Arc::ptr_eq(&found_edge, &fixture.knows));
        assert!(Arc::ptr_eq(
            found_edge.source().node_table(),
            &fixture.person
        ));
        assert_eq!(found_edge.source().edge_columns(), [0]);
        assert_eq!(found_edge.destination().edge_columns(), [1]);
        assert_eq!(found_edge.source().node_columns(), [0]);

        let label = fixture
            .graph
            .find_label("person")
            .expect("label lookup is case-insensitive");
        assert!(Arc::ptr_eq(&label, &fixture.person_label));
        let property = fixture
            .graph
            .find_property_declaration("ID")
            .expect("property lookup is case-insensitive");
        assert!(Arc::ptr_eq(&property, &fixture.id));

        let definition = found_person
            .element()
            .find_property_definition("NAME")
            .expect("element property lookup is case-insensitive");
        assert!(matches!(
            definition.value(),
            GraphPropertyValue::InputColumn(1)
        ));
        assert_eq!(
            found_person.element().input_table().columns()[1].name(),
            "display_name"
        );
        assert_eq!(
            found_person.element().full_name(),
            "catalog.social.PersonTable"
        );
    }

    #[test]
    fn a_property_definition_no_label_exposes_is_still_the_element_tables_own() {
        let id = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
        let balance = Arc::new(InstalledGraphPropertyDeclaration::new(
            "balance",
            Type::Uint64,
        ));
        let account_label = Arc::new(InstalledGraphElementLabel::new(
            "Account",
            vec![Arc::clone(&id)],
        ));
        let account = InstalledGraphElementTable::new(
            "Account",
            ["aml"],
            table(
                "Account",
                vec![
                    ("id", Type::Int64),
                    ("name", Type::String),
                    ("balance", Type::Uint64),
                ],
            ),
            vec![0],
            vec![account_label],
            vec![
                InstalledGraphPropertyDefinition::from_input_column(id, 0),
                InstalledGraphPropertyDefinition::from_input_column(balance, 2),
            ],
        );
        let found = account
            .find_property_definition("BALANCE")
            .expect("an unlabelled definition is still found, case-insensitively");
        assert_eq!(
            (found.value(), found.declaration().ty()),
            (&GraphPropertyValue::InputColumn(2), &Type::Uint64),
            "upstream's own sample `aml` graph gives the Account element table a `balance` \
             definition that no label declares (sample_catalog_impl.cc, \
             LoadBasicAmlPropertyGraphImpl), and the corpus records the resulting node type \
             as GRAPH_NODE(aml)<balance UINT64, id INT64> — so a definition is the element \
             table's whether or not a label repeats it, and requiring label cover here \
             would reject the reference implementation's own catalog. It has to survive \
             with its column binding intact, not merely survive",
        );
        assert_eq!(
            account.property_definitions().len(),
            2,
            "the labelled definition is kept alongside it",
        );
    }

    #[test]
    #[should_panic(expected = "has type String, but input column `id` has type Int64")]
    fn a_direct_property_definition_cannot_lie_about_its_input_type() {
        let declaration = Arc::new(InstalledGraphPropertyDeclaration::new("name", Type::String));
        let label = Arc::new(InstalledGraphElementLabel::new(
            "Person",
            vec![Arc::clone(&declaration)],
        ));
        InstalledGraphElementTable::new(
            "Person",
            ["g"],
            table("person", vec![("id", Type::Int64)]),
            vec![0],
            vec![label],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                declaration,
                0,
            )],
        );
    }

    #[test]
    #[should_panic(expected = "references a node table not owned by this graph")]
    fn an_edge_endpoint_cannot_escape_its_owning_graph() {
        let fixture = fixture();
        SimplePropertyGraph::with_schema(
            ["catalog", "social"],
            fixture.graph.property_declarations,
            fixture.graph.labels,
            Vec::new(),
            vec![fixture.knows],
        );
    }

    #[test]
    #[should_panic(expected = "node and edge tables share one graph-local name namespace")]
    fn node_and_edge_names_share_one_namespace() {
        let fixture = fixture();
        let edge = Arc::new(GraphEdgeTable::new(
            InstalledGraphElementTable::new(
                fixture.person.name(),
                ["catalog", "social"],
                table(
                    "duplicate",
                    vec![("src", Type::Int64), ("dst", Type::Int64)],
                ),
                vec![0, 1],
                Vec::new(),
                Vec::new(),
            ),
            InstalledGraphNodeTableReference::new(Arc::clone(&fixture.person), vec![0], vec![0]),
            InstalledGraphNodeTableReference::new(Arc::clone(&fixture.person), vec![1], vec![0]),
        ));
        SimplePropertyGraph::with_schema(
            ["catalog", "social"],
            fixture.graph.property_declarations,
            fixture.graph.labels,
            fixture.graph.node_tables,
            vec![edge],
        );
    }
}
