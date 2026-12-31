use super::Table;
use crate::ascii::AsciiCase as _;
use crate::error::{Error, Result};
use crate::resolved::visit::{NodeMut, VisitableMut as _};
use crate::resolved::{self as r, Expr};
use crate::types::Type;
use std::sync::Arc;

/// A property graph. A label, property or node table that a part names is the same `Arc` as in
/// these lists. Names are unique ignoring ASCII case; node and edge tables share one namespace.
#[derive(Debug, Clone, Default)]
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

    /// The graph that `sql`, a `CREATE PROPERTY GRAPH` statement, makes of the tables of `catalog`.
    pub fn parse(sql: &str, catalog: &dyn super::Catalog) -> Result<Self> {
        match crate::analyze(sql, catalog)?.statement() {
            r::Statement::CreatePropertyGraph(create) => {
                PropertyGraph::created_by(create, &create.name_path)
            }
            _ => reject!("Expected a CREATE PROPERTY GRAPH statement"),
        }
    }

    /// The graph that `create` declares, with `name_path` as its full name.
    pub fn created_by(create: &r::CreatePropertyGraphStmt, name_path: &[String]) -> Result<Self> {
        let nodes = &create.node_table_list;
        let tables = nodes.iter().chain(&create.edge_table_list);
        let is_measure = |name: &str| {
            let mut definitions = tables
                .clone()
                .flat_map(|table| &table.property_definition_list);
            definitions.any(|definition| {
                definition.is_measure && definition.property_declaration_name.eq_ignore_case(name)
            })
        };
        let mut graph = PropertyGraph::new(name_path);
        let properties = create.property_declaration_list.iter();
        let properties = properties.map(|declared| {
            Arc::new(GraphPropertyDeclaration {
                name: declared.name.clone(),
                ty: declared.ty.clone(),
                is_measure: is_measure(&declared.name),
            })
        });
        graph.property_declarations = properties.collect();
        for label in &create.label_list {
            let properties = label.property_declaration_name_list.iter();
            let label = GraphElementLabel {
                name: label.name.clone(),
                property_declarations: properties.map(|name| graph.declared(name)).collect(),
            };
            graph.labels.push(Arc::new(label));
        }
        for table in nodes {
            let element = graph.element_table(table)?;
            graph.node_tables.push(Arc::new(element));
        }
        for table in &create.edge_table_list {
            let end = |reference: &Option<r::GraphNodeTableReference>| {
                let reference = reference.as_ref().expect("an edge table has two ends");
                let is_meant =
                    |node: &r::GraphElementTable| node.alias == reference.node_table_identifier;
                let at = nodes
                    .iter()
                    .position(is_meant)
                    .expect("an end is a node table");
                GraphNodeTableReference {
                    node_table: Arc::clone(&graph.node_tables[at]),
                    edge_columns: table.table_columns(&reference.edge_table_column_list),
                    node_columns: nodes[at].table_columns(&reference.node_table_column_list),
                }
            };
            let edge = GraphEdgeTable {
                element: graph.element_table(table)?,
                source: end(&table.source_node_reference),
                destination: end(&table.dest_node_reference),
            };
            graph.edge_tables.push(Arc::new(edge));
        }
        Ok(graph)
    }

    fn element_table(&self, table: &r::GraphElementTable) -> Result<GraphElementTable> {
        let labels = table.label_name_list.iter();
        let labels = labels.map(|name| Arc::clone(self.label(name).expect("a declared label")));
        let definitions = table.property_definition_list.iter().map(|definition| {
            Ok(GraphPropertyDefinition {
                declaration: self.declared(&definition.property_declaration_name),
                value: table.property_value(definition)?,
            })
        });
        Ok(GraphElementTable {
            name: table.alias.clone(),
            property_graph_name_path: self.name_path.clone(),
            input_table: Arc::clone(&table.input_scan.table),
            key_columns: table.table_columns(&table.key_list),
            labels: labels.collect(),
            property_definitions: definitions.collect::<Result<_>>()?,
        })
    }

    fn declared(&self, property: &str) -> Arc<GraphPropertyDeclaration> {
        let declaration = self.property_declaration(property);
        Arc::clone(declaration.expect("a declared property"))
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

impl r::GraphElementTable {
    /// The index in the input table of a column that the element table reads.
    fn table_column(&self, column: &r::ResolvedColumn) -> Option<usize> {
        let mut columns = self.input_scan.column_list.iter();
        let at = columns.position(|scanned| scanned.id == column.id)?;
        Some(self.input_scan.column_index_list[at])
    }

    fn table_columns(&self, columns: &[r::ResolvedColumn]) -> Vec<usize> {
        let columns = columns.iter().map(|column| self.table_column(column));
        columns
            .map(|column| column.expect("a column of the table"))
            .collect()
    }

    fn property_value(
        &self,
        definition: &r::GraphPropertyDefinition,
    ) -> Result<GraphPropertyValue> {
        if let Expr::ColumnRef { column, .. } = &definition.expr {
            let column = self.table_column(column).expect("a column of the table");
            return Ok(GraphPropertyValue::InputColumn(column));
        }
        let mut expr = definition.expr.clone();
        let mut unsupported = None;
        expr.for_each_node_mut(|node| match node {
            NodeMut::Expr(
                Expr::Parameter { .. } | Expr::Constant { .. } | Expr::SystemVariable { .. },
            ) => {
                unsupported = Some(
                    "a graph property whose expression names a query parameter, a script variable \
                     or a system variable",
                );
            }
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => match self.table_column(column) {
                Some(index) => column.id = index,
                None => {
                    unsupported.get_or_insert(
                        "a graph property whose expression binds columns of its own — a WITH \
                         expression, say — rather than reading the element table's",
                    );
                }
            },
            _ => {}
        });
        match unsupported {
            Some(feature) => Err(Error::unsupported(feature)),
            None if definition.is_measure => Ok(GraphPropertyValue::Measure(expr)),
            None => Ok(GraphPropertyValue::Expression(expr)),
        }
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
#[derive(Debug, Clone)]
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
    /// An aggregation of properties, which it names in `CatalogColumnRef`s, or an `AGG` of a
    /// measure.
    Measure(Expr),
}

/// A property declaration bound to its value on one element table.
#[derive(Debug, Clone)]
pub struct GraphPropertyDefinition {
    /// The property being defined.
    pub declaration: Arc<GraphPropertyDeclaration>,
    /// How the property's value, of the declared type, is computed.
    pub value: GraphPropertyValue,
}

/// A node table, or what an edge table shares with one.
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

impl GraphElementTable {
    /// The graph's name path and the element table's name, joined with dots.
    pub fn full_name(&self) -> String {
        format!("{}.{}", self.property_graph_name_path.join("."), self.name)
    }
}

/// One endpoint of an edge table: the node table and the columns that join them, pairwise.
#[derive(Debug, Clone)]
pub struct GraphNodeTableReference {
    /// The node table at this endpoint.
    pub node_table: Arc<GraphElementTable>,
    /// The indexes of the edge input table's join columns.
    pub edge_columns: Vec<usize>,
    /// The indexes of the node input table's join columns.
    pub node_columns: Vec<usize>,
}

/// An edge table of a property graph, connecting a source node table to a destination.
#[derive(Debug, Clone)]
pub struct GraphEdgeTable {
    /// The edge table's input table, key, labels and properties.
    pub element: GraphElementTable,
    /// The endpoint edges leave.
    pub source: GraphNodeTableReference,
    /// The endpoint edges reach.
    pub destination: GraphNodeTableReference,
}
