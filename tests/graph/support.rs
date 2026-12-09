use bigquerysql::{SimpleCatalog, catalog::SimplePropertyGraph, resolved as r};

pub(crate) use crate::analysis::{analyzed, analyzed_against, assert_outcomes, rejected_against};

/// A catalog holding one property graph, `g`, with no labels.
pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_property_graph(SimplePropertyGraph::new(["g"]))
}

pub(crate) fn graph_table(statement: &r::Statement) -> &r::GraphTableScan {
    let r::Statement::Query(query) = statement else {
        panic!("a GQL statement resolves as a query statement");
    };
    let r::Scan::GraphTable(table) = &query.query else {
        panic!("a GQL statement has a GraphTableScan query root");
    };
    table
}

pub(crate) fn outer_linear(statement: &r::Statement) -> &r::GraphLinearScan {
    let r::Scan::GraphLinear(outer) = &*graph_table(statement).input_scan else {
        panic!("GraphTableScan input is the outer graph linear scan");
    };
    outer
}

pub(crate) fn inner_linear(statement: &r::Statement) -> &r::GraphLinearScan {
    let r::Scan::GraphLinear(inner) = &outer_linear(statement).scan_list[0] else {
        panic!("the operation block starts with an inner graph linear scan");
    };
    inner
}
