//! The property graphs, tables and functions the statements of each topic read.

use std::sync::Arc;

use bigquerysql::Type::{self, Date, Float64, Int64, String as Text};
use bigquerysql::catalog::{
    Constant, GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyValue, PropertyGraph,
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionArgumentKind,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::resolved::{Statement, Value};
use bigquerysql::types::{MeasureType, StructField};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, analyze};

type Property = Arc<GraphPropertyDeclaration>;
type Label = Arc<GraphElementLabel>;
type Node = Arc<GraphElementTable>;

fn columns(columns: &[(&str, Type)]) -> Vec<Column> {
    let column = |(name, ty): &(&str, Type)| Column::new(*name, ty.clone());
    columns.iter().map(column).collect()
}

fn table(name: &str, of: &[(&str, Type)]) -> SimpleTable {
    SimpleTable::new(name, columns(of))
}

fn property(name: &str, ty: Type) -> Property {
    Arc::new(GraphPropertyDeclaration {
        name: name.to_owned(),
        ty,
        is_measure: false,
    })
}

fn label(name: &str, properties: &[&Property]) -> Label {
    let properties = properties.iter().map(|&property| Arc::clone(property));
    Arc::new(GraphElementLabel {
        name: name.to_owned(),
        property_declarations: properties.collect(),
    })
}

/// An element table over `columns`, whose properties each read the column at their index.
fn element(
    graph: &[&str],
    name: &str,
    columns: &[(&str, Type)],
    key: &[usize],
    label: Option<&Label>,
    properties: &[(&Property, usize)],
) -> GraphElementTable {
    let definition = |&(property, column): &(&Property, usize)| GraphPropertyDefinition {
        declaration: Arc::clone(property),
        value: GraphPropertyValue::InputColumn(column),
    };
    GraphElementTable {
        name: name.to_owned(),
        property_graph_name_path: graph.iter().map(ToString::to_string).collect(),
        input_table: Arc::new(table(name, columns)),
        key_columns: key.to_vec(),
        labels: label.cloned().into_iter().collect(),
        property_definitions: properties.iter().map(definition).collect(),
    }
}

/// An edge between the nodes whose first column its columns at the given indices hold.
fn edge(
    element: GraphElementTable,
    (source, source_column): (&Node, usize),
    (destination, destination_column): (&Node, usize),
) -> Arc<GraphEdgeTable> {
    let end = |node, column| GraphNodeTableReference {
        node_table: Arc::clone(node),
        edge_columns: vec![column],
        node_columns: vec![0],
    };
    Arc::new(GraphEdgeTable {
        element,
        source: end(source, source_column),
        destination: end(destination, destination_column),
    })
}

/// One property graph, `g`, with no labels and no element tables.
pub(crate) fn empty() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(PropertyGraph::new(["g"]))
        .with_table(table("t", &[("x", Int64)]))
}

/// The graph `g` of people who know each other, and `h`, whose names are declared out of order.
pub(crate) fn elements() -> SimpleCatalog {
    let (id, since) = (property("id", Int64), property("since", Date));
    let (person, knows) = (label("Person", &[&id]), label("Knows", &[&since]));
    let node = |name, key, label, properties: &[_]| {
        Arc::new(element(
            &["g"],
            name,
            &[(key, Int64)],
            &[0],
            label,
            properties,
        ))
    };
    let people = node("PersonTable", "person_id", Some(&person), &[(&id, 0)]);
    let unlabeled = node("UnlabeledTable", "node_id", None, &[]);
    let friends = element(
        &["g"],
        "KnowsTable",
        &[
            ("source_id", Int64),
            ("destination_id", Int64),
            ("since", Date),
        ],
        &[0, 1],
        Some(&knows),
        &[(&since, 2)],
    );
    let friends = edge(friends, (&people, 0), (&people, 1));
    SimpleCatalog::new()
        .with_property_graph(PropertyGraph {
            property_declarations: vec![id, since],
            labels: vec![person, knows],
            node_tables: vec![people, unlabeled],
            edge_tables: vec![friends],
            ..PropertyGraph::new(["g"])
        })
        .with_property_graph(unsorted())
        .with_constant(Constant {
            name: "TestConstantString".to_owned(),
            ty: Text,
            value: Some(Value::String("foo".into())),
        })
}

fn unsorted() -> PropertyGraph {
    let (zeta, apple) = (property("Zeta", Int64), property("apple", Int64));
    let nodes = ["Zulu", "alpha", "Mike"].map(|name| {
        let columns = [("id", Int64), ("apple_col", Int64), ("zeta_col", Int64)];
        let properties = [(&apple, 1), (&zeta, 2)];
        Arc::new(element(&["h"], name, &columns, &[0], None, &properties))
    });
    let edges = ["Yankee", "Bravo"].map(|name| {
        let columns = [("source_id", Int64), ("destination_id", Int64)];
        let element = element(&["h"], name, &columns, &[0, 1], None, &[]);
        edge(element, (&nodes[0], 0), (&nodes[0], 1))
    });
    PropertyGraph {
        property_declarations: vec![apple, zeta],
        node_tables: nodes.into(),
        edge_tables: edges.into(),
        ..PropertyGraph::new(["h"])
    }
}

fn function(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    output: &[(&str, Type)],
) -> SimpleTableValuedFunction {
    let signature = TableValuedFunctionSignature {
        arguments,
        result: TableValuedFunctionResult::RelationWithSchema(columns(output)),
    };
    SimpleTableValuedFunction::new([name], signature)
}

/// The graph `ds.g` of one node table, table functions, and a graph for each shape
/// `GRAPH_EXPAND` tells apart.
pub(crate) fn functions() -> SimpleCatalog {
    let scalar = || vec![TableValuedFunctionArgument::scalar("input", Int64)];
    let whole_table = || {
        vec![
            TableValuedFunctionArgument::new(TableValuedFunctionArgumentKind::AnyRelation),
            TableValuedFunctionArgument::scalar("delta", Int64),
        ]
    };
    let value_and_label = [("value", Int64), ("label", Text)];
    let unnamed = [("$col1", Int64), ("value", Int64)];
    let repeated = [("label", Int64), ("Label", Int64), ("value", Int64)];
    [
        function("emit", scalar(), &value_and_label),
        function(
            "takes_float64",
            vec![TableValuedFunctionArgument::positional(Float64)],
            &[("result", Int64)],
        ),
        function("twice", scalar(), &[("a b", Int64), ("A B", Int64)]),
        function("whole_table", whole_table(), &value_and_label),
        function("unnamed_output", whole_table(), &unnamed),
        function("repeated_output", whole_table(), &repeated),
    ]
    .into_iter()
    .fold(
        SimpleCatalog::new(),
        SimpleCatalog::with_table_valued_function,
    )
    .with_property_graph(expandable("g", 1, None, Int64))
    .with_property_graph(expandable("looped", 1, Some(0), Int64))
    .with_property_graph(expandable("unjoined", 2, None, Int64))
    .with_property_graph(expandable("ambiguous", 2, Some(0), Int64))
    .with_property_graph(expandable("joined", 2, Some(1), Int64))
    .with_property_graph(expandable("retyped", 2, Some(1), Text))
    .with_property_graph(one_table("unsorted", &["Zeta", "apple", "Bravo"]))
    .with_property_graph(measured())
    .with_property_graph(linked("chain", &["ab", "bc"]))
    .with_property_graph(linked("fork", &["ab", "ac"]))
    .with_property_graph(linked("parallel", &["ab", "ab"]))
    .with_property_graph(linked("diamond", &["ab", "ac", "bd", "cd"]))
    .with_property_graph(linked("two_roots", &["ab", "cb"]))
    .with_property_graph(linked("behind_parallel", &["ab", "ab", "bc"]))
    .with_property_graph(linked("uneven", &["ab", "ac", "bc"]))
    .with_property_graph(own_rows())
    .with_property_graph(linked(
        "crowded",
        &["ab", "bc", "cd", "de", "ef", "fg", "gh", "hi", "ij", "jk"],
    ))
    .with_property_graph(linked("entangled", &["ab"; 11]))
}

/// The graph `ds.<name>` of node tables with names of one letter and the edges `e0`, `e1` and so
/// on, each from its first letter to its second.
fn linked(name: &str, edges: &[&str]) -> PropertyGraph {
    let graph = ["ds", name];
    let (id, s) = (property("id", Int64), property("s", Int64));
    let (node, link) = (label("Node", &[&id]), label("Link", &[&s]));
    let mut names: Vec<char> = edges.iter().flat_map(|edge| edge.chars()).collect();
    names.sort_unstable();
    names.dedup();
    let nodes = names.iter().map(|name| {
        let (name, columns, properties) = (name.to_string(), [("id", Int64)], [(&id, 0)]);
        let element = element(&graph, &name, &columns, &[0], Some(&node), &properties);
        Arc::new(element)
    });
    let nodes: Vec<Node> = nodes.collect();
    let edges = edges.iter().zip(0..).map(|(ends, position)| {
        let end = |at| {
            let end = ends.chars().nth(at);
            let of_that_name = |name: &char| Some(*name) == end;
            &nodes[names.iter().position(of_that_name).expect("a node table")]
        };
        let (name, columns) = (format!("e{position}"), [("s", Int64), ("d", Int64)]);
        let element = element(&graph, &name, &columns, &[0], Some(&link), &[(&s, 0)]);
        edge(element, (end(0), 0), (end(1), 1))
    });
    PropertyGraph {
        edge_tables: edges.collect(),
        property_declarations: vec![id.clone(), s.clone()],
        labels: vec![node.clone(), link.clone()],
        node_tables: nodes.clone(),
        ..PropertyGraph::new(graph)
    }
}

/// The graph `ds.<name>` of one or two node tables and an edge between them that is keyed by the
/// column at `edge_key`: 0 is a column of its own and 1 the source node. The edge's property has
/// the type `renamed` and the name of the column holding the source node if that is not `INT64`.
/// The property `id` renames the key of the node table of `g`.
fn expandable(
    name: &str,
    node_tables: usize,
    edge_key: Option<usize>,
    renamed: Type,
) -> PropertyGraph {
    let graph = ["ds", name];
    let id = property("id", Int64);
    let person = label("Person", &[&id]);
    let key = if name == "g" { "person_id" } else { "id" };
    let nodes: Vec<Node> = ["PersonTable", "OtherTable"][..node_tables]
        .iter()
        .map(|name| {
            let columns = [(key, Int64)];
            Arc::new(element(
                &graph,
                name,
                &columns,
                &[0],
                Some(&person),
                &[(&id, 0)],
            ))
        })
        .collect();
    let since = if renamed == Int64 {
        "since"
    } else {
        "source_id"
    };
    let since = property(since, renamed.clone());
    let knows = label("Knows", &[&since]);
    let edges = edge_key.map(|key| {
        let columns = [
            ("edge_id", renamed),
            ("source_id", Int64),
            ("destination_id", Int64),
        ];
        let properties = [(&since, 0)];
        let element = element(
            &graph,
            "LinkTable",
            &columns,
            &[key],
            Some(&knows),
            &properties,
        );
        edge(element, (&nodes[0], 1), (&nodes[node_tables - 1], 2))
    });
    PropertyGraph {
        property_declarations: vec![id, since],
        labels: vec![person, knows],
        node_tables: nodes,
        edge_tables: edges.into_iter().collect(),
        ..PropertyGraph::new(graph)
    }
}

/// The graph `ds.<name>` of one node table with these properties.
fn one_table(name: &str, properties: &[&str]) -> PropertyGraph {
    let graph = ["ds", name];
    let declared: Vec<_> = (properties.iter())
        .map(|name| property(name, Int64))
        .collect();
    let columns: Vec<_> = properties.iter().map(|name| (*name, Int64)).collect();
    let definitions: Vec<_> = declared.iter().zip(0..).collect();
    let person = label("Person", &declared.iter().collect::<Vec<_>>());
    let element = element(
        &graph,
        "PersonTable",
        &columns,
        &[0],
        Some(&person),
        &definitions,
    );
    PropertyGraph {
        labels: vec![person],
        node_tables: vec![Arc::new(element)],
        property_declarations: declared,
        ..PropertyGraph::new(graph)
    }
}

/// The graph `ds.measured`, whose node table has the properties `id` and `score` and measures of
/// them.
fn measured() -> PropertyGraph {
    let mut graph = one_table("measured", &["id", "score"]);
    let sql = "CREATE PROPERTY GRAPH g NODE TABLES (nodes KEY(id) PROPERTIES(id, score, \
               MEASURE(SUM(score)) AS total, MEASURE(AGG(total) / COUNT(DISTINCT id)) AS mean))";
    let nodes = table("nodes", &[("id", Int64), ("score", Int64)]);
    let analysis = analyze(sql, &SimpleCatalog::new().with_table(nodes)).expect("a valid graph");
    let Statement::CreatePropertyGraph(create) = analysis.statement() else {
        panic!("{sql} creates a graph")
    };
    let mut element = GraphElementTable::clone(&graph.node_tables[0]);
    for definition in &create.node_table_list[0].property_definition_list {
        if definition.is_measure {
            let declaration = Arc::new(GraphPropertyDeclaration {
                name: definition.property_declaration_name.clone(),
                ty: definition.expr.ty().clone(),
                is_measure: true,
            });
            graph.property_declarations.push(Arc::clone(&declaration));
            element.property_definitions.push(GraphPropertyDefinition {
                declaration,
                value: GraphPropertyValue::Measure(definition.expr.clone()),
            });
        }
    }
    graph.node_tables = vec![Arc::new(element)];
    graph
}

/// A graph whose edges are the rows of the node table that they start from.
fn own_rows() -> PropertyGraph {
    let mut graph = linked("own_rows", &["ab"]);
    let mut node = GraphElementTable::clone(&graph.node_tables[0]);
    node.input_table = Arc::new(table("a", &[("id", Int64), ("b_id", Int64)]));
    let node = Arc::new(node);
    let mut edge = GraphEdgeTable::clone(&graph.edge_tables[0]);
    edge.element.input_table = Arc::clone(&node.input_table);
    edge.element.property_definitions.clear();
    edge.source.node_table = Arc::clone(&node);
    graph.node_tables[0] = node;
    graph.edge_tables = vec![Arc::new(edge)];
    graph
}

/// Tables with columns of a `MEASURE` type, each a type of its own.
pub(crate) fn measures() -> SimpleCatalog {
    let measure = |ty| Type::Measure(Arc::new(MeasureType::new(ty)));
    let total = Type::Struct(Arc::new(vec![StructField::named("total", Int64)]));
    let nested = Type::Struct(Arc::new(vec![StructField::named("m", measure(Int64))]));
    SimpleCatalog::new()
        .with_table(table("measures", &[("m", measure(Int64))]))
        .with_table(table("keyed", &[("k", Int64), ("m", measure(Int64))]))
        .with_table(table(
            "pair",
            &[("m", measure(Int64)), ("n", measure(Int64))],
        ))
        .with_table(table("totals", &[("m", measure(total))]))
        .with_table(table("nested", &[("a", Type::Array(Arc::new(nested)))]))
        .with_table(table(
            "metrics",
            &[("n_metric", measure(Int64)), ("n_key", Int64)],
        ))
}

pub(crate) fn nodes() -> SimpleCatalog {
    let columns = [("key", Int64), ("quantity", Int64), ("price", Int64)];
    SimpleCatalog::new().with_table(table("nodes", &columns))
}
