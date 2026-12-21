use super::{
    support::{analyzed, catalog},
    tree,
};
use bigquerysql::dialect::ErrorExt as _;

#[test]
fn a_costed_path_is_resolved_a_second_time_and_its_first_pass_keeps_its_column_ids() {
    let output_id = |sql: &str| {
        let bigquerysql::resolved::Statement::Query(query) = analyzed(sql) else {
            panic!("a GQL statement resolves as a query statement");
        };
        query.output_columns[0].column.id
    };
    assert_eq!(output_id("GRAPH g MATCH (a)-[e]->(b) RETURN 1 AS x"), 4);
    assert_eq!(
        output_id("GRAPH g MATCH (a)-[e COST 1]->(b) RETURN 1 AS x"),
        7,
        "GoogleSQL's ResolvePathPatternList resolves a path that carries an edge cost again \
         once the cost supertype is known, and the discarded first resolution consumes column \
         ids 1-3; graph_cost_supertype.test records every costed tree numbered past it, so the \
         second pass is the tree's identity and not a cost to optimise away",
    );
}

#[test]
fn catalog_lookup_precedes_pattern_validation() {
    let sql = "GRAPH missing MATCH ((a)){1, 3} RETURN 1 AS x";
    assert_eq!(
        tree(&catalog(), sql).unwrap_err().upstream_string(),
        "ERROR: Not found: Property graph missing"
    );
}
