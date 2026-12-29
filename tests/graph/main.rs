use bigquerysql::catalog::PropertyGraph;
use bigquerysql::{AnalyzeOptions, Catalog, QueryParameters, SimpleCatalog, Type, analyze};

#[path = "../support/well_formed.rs"]
mod well_formed;

#[path = "../support/analysis.rs"]
mod analysis;

#[path = "../support/cases.rs"]
mod cases;

mod catalogs;
use catalogs::empty as catalog;

#[test]
fn case_files_have_their_recorded_outcomes() {
    let options = AnalyzeOptions {
        query_parameters: QueryParameters::named([
            ("b", Type::Bool),
            ("f", Type::Float64),
            ("i", Type::Int64),
            ("s", Type::String),
        ]),
        ..AnalyzeOptions::default()
    };
    cases::assert_case_files("tests/graph", |topic| {
        let catalog = match topic {
            "element" | "shaping" => catalogs::elements(),
            "measure" => catalogs::measures(),
            "measure_declaration" => catalogs::nodes(),
            "tvf" => catalogs::functions(),
            _ => catalogs::empty(),
        };
        let options = options.clone();
        move |sql: &str| analysis::tree_with(&catalog, &options, sql)
    });
}

#[test]
fn a_property_the_graph_does_not_declare_is_a_catalog_failure() {
    let graph = catalogs::elements().find_property_graph(&["g"]);
    let mut graph = PropertyGraph::clone(&graph.expect("the graph exists"));
    graph.property_declarations.clear();
    let catalog = SimpleCatalog::new().with_property_graph(graph);
    for (sql, column) in [
        ("GRAPH g MATCH (n) RETURN n.id AS id", 28),
        ("GRAPH g MATCH (n {id: 1}) RETURN 1 AS one", 19),
    ] {
        let error = analyze(sql, &catalog).unwrap_err();
        let expected = format!("No declaration found for property 'id'. at [1:{column}]");
        assert_eq!(error.to_string(), expected);
    }
}
