//! The property graphs, tables and functions the statements of each topic read.

use crate::schema::{columns, table};
use bigquerysql::Type::{self, Float64, Int64};
use bigquerysql::catalog::{
    PropertyGraph, SimpleTableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionSignature,
};
use bigquerysql::types::{MeasureType, StructField};
use bigquerysql::{Column, SimpleCatalog, SimpleTable};
use std::sync::Arc;

fn graph(tables: &SimpleCatalog, sql: &str) -> PropertyGraph {
    PropertyGraph::parse(sql, tables).unwrap_or_else(|error| panic!("{sql}: {error}"))
}

/// One property graph, `g`, with no labels and no element tables.
pub(crate) fn empty() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(PropertyGraph::new(["g"]))
        .with_table(table("t", "x INT64"))
}

/// The graph `g` of people who know each other, and `h`, whose names are declared out of order.
pub(crate) fn elements() -> SimpleCatalog {
    let tables = SimpleCatalog::new()
        .with_table(table("nodes", "id INT64, apple_col INT64, zeta_col INT64"))
        .with_table(table(
            "edges",
            "source_id INT64, destination_id INT64, since DATE",
        ));
    let mut people = graph(
        &tables,
        "CREATE PROPERTY GRAPH g
        NODE TABLES (
            nodes AS PersonTable KEY(id) LABEL Person PROPERTIES(id),
            nodes AS UnlabeledTable KEY(id) NO PROPERTIES
        )
        EDGE TABLES (
            edges AS KnowsTable KEY(source_id, destination_id)
                SOURCE KEY(source_id) REFERENCES PersonTable(id)
                DESTINATION KEY(destination_id) REFERENCES PersonTable(id)
                LABEL Knows PROPERTIES(since)
        )",
    );
    Arc::make_mut(&mut people.node_tables[1]).labels.clear();
    (people.labels).retain(|label| label.name != "UnlabeledTable");
    let unsorted = graph(
        &tables,
        "CREATE PROPERTY GRAPH h
        NODE TABLES (
            nodes AS Zulu KEY(id) PROPERTIES(apple_col AS apple, zeta_col AS Zeta),
            nodes AS alpha KEY(id) PROPERTIES(apple_col AS apple, zeta_col AS Zeta),
            nodes AS Mike KEY(id) PROPERTIES(apple_col AS apple, zeta_col AS Zeta)
        )
        EDGE TABLES (
            edges AS Yankee KEY(source_id) SOURCE KEY(source_id) REFERENCES Zulu(id)
                DESTINATION KEY(destination_id) REFERENCES Zulu(id) NO PROPERTIES,
            edges AS Bravo KEY(source_id) SOURCE KEY(source_id) REFERENCES Zulu(id)
                DESTINATION KEY(destination_id) REFERENCES Zulu(id) NO PROPERTIES
        )",
    );
    SimpleCatalog::new()
        .with_property_graph(people)
        .with_property_graph(unsorted)
}

fn function(
    name: &str,
    arguments: Vec<TableValuedFunctionArgument>,
    output: &str,
) -> SimpleTableValuedFunction {
    let signature = TableValuedFunctionSignature {
        arguments,
        result: Some(columns(output)),
    };
    SimpleTableValuedFunction::new([name], signature)
}

/// Graphs for the shapes that `GRAPH_EXPAND` tells apart: a name in `ds`, the node tables, and after
/// `|` the edge tables.
const EXPANDED: &str = "\
g people AS PersonTable KEY(person_id) LABEL Person PROPERTIES(person_id AS id)
unjoined ids AS PersonTable KEY(id) LABEL Person, ids AS OtherTable KEY(id) LABEL Person
looped ids AS PersonTable KEY(id) LABEL Person | links AS LinkTable KEY(edge_id) SOURCE KEY(source_id) REFERENCES PersonTable(id) DESTINATION KEY(destination_id) REFERENCES PersonTable(id) LABEL Knows PROPERTIES(edge_id AS since)
ambiguous ids AS PersonTable KEY(id) LABEL Person, ids AS OtherTable KEY(id) LABEL Person | links AS LinkTable KEY(edge_id) SOURCE KEY(source_id) REFERENCES PersonTable(id) DESTINATION KEY(destination_id) REFERENCES OtherTable(id) LABEL Knows PROPERTIES(edge_id AS since)
joined ids AS PersonTable KEY(id) LABEL Person, ids AS OtherTable KEY(id) LABEL Person | links AS LinkTable KEY(source_id) SOURCE KEY(source_id) REFERENCES PersonTable(id) DESTINATION KEY(destination_id) REFERENCES OtherTable(id) LABEL Knows PROPERTIES(edge_id AS since)
retyped ids AS PersonTable KEY(id) LABEL Person, ids AS OtherTable KEY(id) LABEL Person | named_links AS LinkTable KEY(source_id) SOURCE KEY(source_id) REFERENCES PersonTable(id) DESTINATION KEY(destination_id) REFERENCES OtherTable(id) LABEL Knows PROPERTIES(edge_id AS source_id)
unsorted three AS PersonTable KEY(Zeta) LABEL Person
measured scores AS PersonTable KEY(id) LABEL Person PROPERTIES(id, score, MEASURE(SUM(score)) AS total, MEASURE(AGG(total) / COUNT(DISTINCT id)) AS mean)
own_rows a_rows AS a KEY(id) LABEL Node PROPERTIES(id), ids AS b KEY(id) LABEL Node | a_rows AS e0 KEY(id) SOURCE KEY(id) REFERENCES a(id) DESTINATION KEY(b_id) REFERENCES b(id) LABEL Link NO PROPERTIES";

/// Graphs whose node tables have names of one letter, with an edge table for each two letters.
const LINKED: &str = "\
chain ab bc
fork ab ac
parallel ab ab
diamond ab ac bd cd
two_roots ab cb
behind_parallel ab ab bc
uneven ab ac bc
crowded ab bc cd de ef fg gh hi ij jk
entangled ab ab ab ab ab ab ab ab ab ab ab";

/// Table functions, and the graphs of [`EXPANDED`] and [`LINKED`].
pub(crate) fn functions() -> SimpleCatalog {
    let scalar = || vec![TableValuedFunctionArgument::scalar("input", Int64)];
    let whole_table = || {
        vec![
            TableValuedFunctionArgument::new(TableValuedFunctionArgumentKind::AnyRelation),
            TableValuedFunctionArgument::scalar("delta", Int64),
        ]
    };
    let positional = vec![TableValuedFunctionArgument::positional(Float64)];
    let functions = [
        function("emit", scalar(), "value INT64, label STRING"),
        function("takes_float64", positional, "result INT64"),
        function("twice", scalar(), "`a b` INT64, `A B` INT64"),
        function("whole_table", whole_table(), "value INT64, label STRING"),
        function(
            "unnamed_output",
            whole_table(),
            "`$col1` INT64, value INT64",
        ),
        function(
            "repeated_output",
            whole_table(),
            "label INT64, Label INT64, value INT64",
        ),
    ];
    let catalog = functions.into_iter().fold(
        SimpleCatalog::new(),
        SimpleCatalog::with_table_valued_function,
    );
    let tables = [
        ("people", "person_id INT64"),
        ("ids", "id INT64"),
        (
            "links",
            "edge_id INT64, source_id INT64, destination_id INT64",
        ),
        (
            "named_links",
            "edge_id STRING, source_id INT64, destination_id INT64",
        ),
        ("three", "Zeta INT64, apple INT64, Bravo INT64"),
        ("scores", "id INT64, score INT64"),
        ("a_rows", "id INT64, b_id INT64"),
        ("edges", "s INT64, d INT64"),
    ];
    let tables = tables
        .into_iter()
        .fold(SimpleCatalog::new(), |catalog, (name, columns)| {
            catalog.with_table(table(name, columns))
        });
    let expanded = EXPANDED.lines().map(|line| {
        let (name, elements) = line.split_once(' ').expect("a name and tables");
        let elements = elements.replace(" | ", ") EDGE TABLES (");
        format!("CREATE PROPERTY GRAPH ds.{name} NODE TABLES ({elements})")
    });
    let graphs = expanded.chain(LINKED.lines().map(linked));
    graphs.fold(catalog, |catalog, sql| {
        catalog.with_property_graph(graph(&tables, &sql))
    })
}

/// The statement for a line of [`LINKED`].
fn linked(line: &str) -> String {
    let (name, links) = line.split_once(' ').expect("a name and links");
    let mut nodes: Vec<char> = links.chars().filter(|c| *c != ' ').collect();
    nodes.sort_unstable();
    nodes.dedup();
    let nodes = nodes
        .iter()
        .map(|node| format!("ids AS {node} KEY(id) LABEL Node"));
    let edges = links.split(' ').enumerate().map(|(at, ends)| {
        let (source, destination) = ends.split_at(1);
        format!(
            "edges AS e{at} KEY(s) SOURCE KEY(s) REFERENCES {source}(id) \
             DESTINATION KEY(d) REFERENCES {destination}(id) LABEL Link PROPERTIES(s)"
        )
    });
    let (nodes, edges): (Vec<_>, Vec<_>) = (nodes.collect(), edges.collect());
    format!(
        "CREATE PROPERTY GRAPH ds.{name} NODE TABLES ({}) EDGE TABLES ({})",
        nodes.join(", "),
        edges.join(", ")
    )
}

/// Tables with columns of a `MEASURE` type, each a type of its own.
pub(crate) fn measures() -> SimpleCatalog {
    let measure = |name, ty| Column::new(name, Type::Measure(Arc::new(MeasureType::new(ty))));
    let key = |name| Column::new(name, Int64);
    let total = Type::Struct(Arc::new(vec![StructField::named("total", Int64)]));
    let nested = Type::Struct(Arc::new(vec![StructField::named(
        "m",
        measure("m", Int64).ty,
    )]));
    let tables = [
        ("measures", vec![measure("m", Int64)]),
        ("keyed", vec![key("k"), measure("m", Int64)]),
        ("pair", vec![measure("m", Int64), measure("n", Int64)]),
        ("totals", vec![measure("m", total)]),
        (
            "nested",
            vec![Column::new("a", Type::Array(Arc::new(nested)))],
        ),
        ("metrics", vec![measure("n_metric", Int64), key("n_key")]),
    ];
    tables
        .into_iter()
        .fold(SimpleCatalog::new(), |catalog, (name, columns)| {
            catalog.with_table(SimpleTable::new(name, columns))
        })
}

pub(crate) fn nodes() -> SimpleCatalog {
    SimpleCatalog::new().with_table(table("nodes", "key INT64, quantity INT64, price INT64"))
}
