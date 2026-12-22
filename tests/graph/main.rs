use std::sync::Arc;

use bigquerysql::catalog::{
    CatalogError, GraphEdgeTable, GraphElementLabel, GraphNodeTable, GraphPropertyDeclaration,
    PropertyGraph,
};
use bigquerysql::{AnalyzeOptions, Catalog, QueryParameters, Type, analyze};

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
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("b", Type::Bool),
        ("f", Type::Float64),
        ("i", Type::Int64),
        ("s", Type::String),
    ]));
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

/// The graph of [`catalogs::elements`] without its property declarations.
#[derive(Debug)]
struct Undeclared(Arc<dyn PropertyGraph>);

impl PropertyGraph for Undeclared {
    fn name_path(&self) -> &[String] {
        self.0.name_path()
    }
    fn node_tables(&self) -> &[Arc<GraphNodeTable>] {
        self.0.node_tables()
    }
    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>] {
        self.0.edge_tables()
    }
    fn labels(&self) -> &[Arc<GraphElementLabel>] {
        self.0.labels()
    }
    fn property_declarations(&self) -> &[Arc<GraphPropertyDeclaration>] {
        &[]
    }
}

impl Catalog for Undeclared {
    fn find_property_graph(&self, _: &[&str]) -> Result<Arc<dyn PropertyGraph>, CatalogError> {
        Ok(Arc::new(Self(Arc::clone(&self.0))))
    }
}

#[test]
fn a_property_the_graph_does_not_declare_is_a_catalog_failure() {
    let graph = catalogs::elements().find_property_graph(&["g"]);
    let catalog = Undeclared(graph.expect("the graph exists"));
    for (sql, column) in [
        ("GRAPH g MATCH (n) RETURN n.id AS id", 28),
        ("GRAPH g MATCH (n {id: 1}) RETURN 1 AS one", 19),
    ] {
        let error = analyze(sql, &catalog).unwrap_err();
        let expected = format!("No declaration found for property 'id'. at [1:{column}]");
        assert_eq!(error.to_string(), expected);
    }
}
