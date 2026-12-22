//! The property graphs, tables and functions the statements of each topic read.

use std::sync::Arc;

use bigquerysql::Type::{self, Date, Float64, Int64, String as Text};
use bigquerysql::catalog::{
    GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyKind, SimpleConstant,
    SimplePropertyGraph, SimpleTableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionOutput, TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::types::{MeasureType, StructField};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, resolved::Value};

type Property = Arc<GraphPropertyDeclaration>;
type Label = Arc<GraphElementLabel>;
type Node = Arc<GraphNodeTable>;

fn columns(columns: &[(&str, Type)]) -> Vec<Column> {
    let column = |(name, ty): &(&str, Type)| Column::new(*name, ty.clone());
    columns.iter().map(column).collect()
}

fn table(name: &str, of: &[(&str, Type)]) -> SimpleTable {
    SimpleTable::new(name, columns(of))
}

fn property(name: &str, ty: Type) -> Property {
    Arc::new(GraphPropertyDeclaration::new(name, ty))
}

fn label(name: &str, properties: &[&Property]) -> Label {
    let properties = properties.iter().map(|&property| Arc::clone(property));
    Arc::new(GraphElementLabel::new(name, properties.collect()))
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
    let definition = |&(property, column): &(&Property, usize)| {
        GraphPropertyDefinition::from_input_column(Arc::clone(property), column)
    };
    GraphElementTable::new(
        name,
        graph.iter().copied(),
        Arc::new(table(name, columns)),
        key.to_vec(),
        label.cloned().into_iter().collect(),
        properties.iter().map(definition).collect(),
    )
}

/// An edge between the nodes whose first column its columns at the given indices hold.
fn edge(
    element: GraphElementTable,
    (source, source_column): (&Node, usize),
    (destination, destination_column): (&Node, usize),
) -> Arc<GraphEdgeTable> {
    let end =
        |node: &Node, column| GraphNodeTableReference::new(Arc::clone(node), vec![column], vec![0]);
    Arc::new(GraphEdgeTable::new(
        element,
        end(source, source_column),
        end(destination, destination_column),
    ))
}

/// One property graph, `g`, with no labels and no element tables.
pub(crate) fn empty() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_table(table("t", &[("x", Int64)]))
}

/// The graph `g` of people who know each other, and `h`, whose names are declared out of order.
pub(crate) fn elements() -> SimpleCatalog {
    let (id, since) = (property("id", Int64), property("since", Date));
    let (person, knows) = (label("Person", &[&id]), label("Knows", &[&since]));
    let node = |name, key, label, properties: &[_]| {
        let element = element(&["g"], name, &[(key, Int64)], &[0], label, properties);
        Arc::new(GraphNodeTable::new(element))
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
        .with_property_graph(SimplePropertyGraph::with_schema(
            ["g"],
            vec![id, since],
            vec![person, knows],
            vec![people, unlabeled],
            vec![friends],
        ))
        .with_property_graph(unsorted())
        .with_constant(SimpleConstant::new(
            ["TestConstantString"],
            Text,
            Value::String("foo".into()),
        ))
}

fn unsorted() -> SimplePropertyGraph {
    let (zeta, apple) = (property("Zeta", Int64), property("apple", Int64));
    let nodes = ["Zulu", "alpha", "Mike"].map(|name| {
        let columns = [("id", Int64), ("apple_col", Int64), ("zeta_col", Int64)];
        let properties = [(&apple, 1), (&zeta, 2)];
        let element = element(&["h"], name, &columns, &[0], None, &properties);
        Arc::new(GraphNodeTable::new(element))
    });
    let edges = ["Yankee", "Bravo"].map(|name| {
        let columns = [("source_id", Int64), ("destination_id", Int64)];
        let element = element(&["h"], name, &columns, &[0, 1], None, &[]);
        edge(element, (&nodes[0], 0), (&nodes[0], 1))
    });
    let properties = vec![apple, zeta];
    SimplePropertyGraph::with_schema(["h"], properties, vec![], nodes.into(), edges.into())
}

fn function(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    output: &[(&str, Type)],
) -> SimpleTableValuedFunction {
    let output = columns(output);
    let signature = TableValuedFunctionSignature {
        arguments,
        result: TableValuedFunctionResult::RelationWithSchema(output.clone()),
    };
    SimpleTableValuedFunction::new([name], signature, TableValuedFunctionOutput::Fixed(output))
}

/// The graph `ds.g` of one node table, table functions, and a graph for each shape
/// `GRAPH_EXPAND` tells apart.
pub(crate) fn functions() -> SimpleCatalog {
    let scalar = || vec![TableValuedFunctionArgument::scalar("input", Int64)];
    let whole_table = || {
        vec![
            TableValuedFunctionArgument::any_relation(),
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
    .with_property_graph(one_table("unsorted", &["Zeta", "apple", "Bravo"], None))
    .with_property_graph(one_table("measured", &["id"], Some("score")))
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
) -> SimplePropertyGraph {
    let graph = ["ds", name];
    let id = property("id", Int64);
    let person = label("Person", &[&id]);
    let key = if name == "g" { "person_id" } else { "id" };
    let nodes: Vec<Node> = ["PersonTable", "OtherTable"][..node_tables]
        .iter()
        .map(|name| {
            let columns = [(key, Int64)];
            let element = element(&graph, name, &columns, &[0], Some(&person), &[(&id, 0)]);
            Arc::new(GraphNodeTable::new(element))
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
    SimplePropertyGraph::with_schema(
        graph,
        vec![id, since],
        vec![person, knows],
        nodes,
        edges.into_iter().collect(),
    )
}

/// The graph `ds.<name>` of one node table with these properties, the last one a measure.
fn one_table(name: &str, properties: &[&str], measure: Option<&str>) -> SimplePropertyGraph {
    let graph = ["ds", name];
    let mut declared: Vec<_> = properties
        .iter()
        .map(|name| property(name, Int64))
        .collect();
    declared.extend(measure.map(|name| {
        let kind = GraphPropertyKind::Measure;
        Arc::new(GraphPropertyDeclaration::of_kind(name, Int64, kind))
    }));
    let columns: Vec<_> = declared
        .iter()
        .map(|property| (property.name(), Int64))
        .collect();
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
    let node = Arc::new(GraphNodeTable::new(element));
    SimplePropertyGraph::with_schema(graph, declared.clone(), vec![person], vec![node], vec![])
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
