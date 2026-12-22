use std::sync::Arc;

use bigquerysql::catalog::{
    CatalogError, GraphEdgeTable, GraphElementLabel, GraphNodeTable, GraphPropertyDeclaration,
    GraphPropertyValue, PropertyGraph,
};
use bigquerysql::resolved::validate::{ViolationKind, validate};
use bigquerysql::resolved::visit::{NodeMut, VisitableMut};
use bigquerysql::resolved::{Expr, GraphExpandCall, GraphExpandJoin, Statement};
use bigquerysql::resolved::{Scan, TableValuedFunctionIdentity};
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

fn violations(statement: &Statement) -> Vec<ViolationKind> {
    let found = validate(statement);
    found.iter().map(|violation| violation.kind).collect()
}

#[test]
fn validation_checks_what_graph_expand_reads_and_joins() {
    use ViolationKind::{BadGraphReference, LengthMismatch, TableIndexMismatch};
    type Change = fn(&mut GraphExpandCall, &mut GraphExpandJoin);
    const BEYOND: GraphPropertyValue = GraphPropertyValue::InputColumn(9);
    let changes: [(Change, &[ViolationKind]); 5] = [
        (|call, _| call.values[0] = BEYOND, &[TableIndexMismatch]),
        (|_, to| to.edge_values[1] = BEYOND, &[TableIndexMismatch]),
        (
            |_, to| to.values.push(to.values[0].clone()),
            &[LengthMismatch],
        ),
        (
            |call, to| std::mem::swap(&mut call.node_table, &mut to.node_table),
            &[],
        ),
        (
            |call, to| call.node_table = Arc::clone(&to.node_table),
            &[BadGraphReference],
        ),
    ];
    let sql = "SELECT * FROM GRAPH_EXPAND('ds.joined')";
    let resolved = analysis::analyzed_against(&catalogs::functions(), sql);
    for (at, (change, expected)) in changes.into_iter().enumerate() {
        let mut statement = resolved.clone();
        statement.for_each_node_mut(|node| {
            if let NodeMut::Scan(Scan::Tvf(scan)) = node
                && let TableValuedFunctionIdentity::GraphExpand(call) = &mut scan.tvf
            {
                let mut joined = call.joined.take().expect("the graph has an edge");
                change(call, &mut joined);
                call.joined = Some(joined);
            }
        });
        assert_eq!(violations(&statement), expected, "change {at}");
    }
}

#[test]
fn validation_keeps_property_references_inside_their_measure() {
    let property = |name: &str, ty| Expr::CatalogColumnRef {
        name: name.into(),
        ty,
    };
    let sql = "CREATE PROPERTY GRAPH g NODE TABLES (nodes KEY(key) \
               PROPERTIES(key, quantity AS q, MEASURE(SUM(q)) AS metric))";
    let resolved = analysis::analyzed_against(&catalogs::nodes(), sql);
    for mutation in 0..4 {
        let mut statement = resolved.clone();
        let Statement::CreatePropertyGraph(graph) = &mut statement else {
            unreachable!()
        };
        let key = graph.node_table_list[0].key_list[0].clone();
        let measure = &mut graph.node_table_list[0].property_definition_list[2];
        let Expr::AggregateFunctionCall(sum) = &mut measure.expr else {
            unreachable!()
        };
        match mutation {
            0 => measure.is_measure = false,
            1 => sum.args[0] = property("missing", Type::Int64),
            2 => sum.args[0] = property("q", Type::String),
            _ => sum.args[0] = key,
        }
        let found = violations(&statement);
        assert!(
            found.contains(&ViolationKind::BadGraphReference),
            "{mutation}"
        );
    }
    let mut query = analysis::analyzed_against(&catalog(), "SELECT 1 AS x");
    query.for_each_node_mut(|node| {
        if let NodeMut::Scan(Scan::Project(project)) = node {
            project.exprs[0].expr = property("q", Type::Int64);
        }
    });
    assert!(violations(&query).contains(&ViolationKind::BadGraphReference));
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
