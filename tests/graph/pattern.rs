use super::support::{analyzed, assert_outcomes, catalog, rejected_against};
use bigquerysql::dialect::ErrorExt as _;

#[test]
fn a_where_and_a_cost_write_their_lines_at_the_depth_of_the_scan_that_owns_them() {
    assert_eq!(
        analyzed("GRAPH g MATCH (n WHERE 1 > 0) WHERE 2 > 0 RETURN 1 AS x").debug_string(),
        "\
QueryStmt
  output_columns:
    x := $graph_table.x#2 [INT64]
  GraphTableScan(g) [$graph_table.x#2]
    GraphLinearScan [$graph_table.x#2]
      GraphLinearScan [$graph_table.x#2]
        GraphPatternScan [$element_table.n#1]
          filter: $greater(Literal(Int64(2)) [INT64], Literal(Int64(0)) [INT64]) [BOOL]
          GraphPathScan [$element_table.n#1]
            head: $element_table.n#1, tail: $element_table.n#1
            GraphNodeScan [$element_table.n#1]
              label: (% | !%)
              filter: $greater(Literal(Int64(1)) [INT64], Literal(Int64(0)) [INT64]) [BOOL]
          input:
            SingleRowScan
        ProjectScan [$graph_table.x#2]
          x#2 := Literal(Int64(1)) [INT64]
          GraphRefScan [$element_table.n#1]
",
        "the graph pattern's WHERE and an element's own WHERE write the same label one \
         nesting level apart, so only a whole dump tells the two lines apart",
    );

    assert_eq!(
        analyzed("GRAPH g MATCH ANY CHEAPEST ((a)-[e COST 1]->(b) WHERE 3 > 0) RETURN 1 AS x")
            .debug_string(),
        "\
QueryStmt
  output_columns:
    x := $graph_table.x#7 [INT64]
  GraphTableScan(g) [$graph_table.x#7]
    GraphLinearScan [$graph_table.x#7]
      GraphLinearScan [$graph_table.x#7]
        GraphPatternScan [$element_table.a#4, $element_table.e#5, $element_table.b#6]
          GraphPathScan [$element_table.a#4, $element_table.e#5, $element_table.b#6]
            head: $element_table.a#4, tail: $element_table.b#6
            search: Cheapest
            GraphPathScan [$element_table.a#4, $element_table.e#5, $element_table.b#6]
              head: $element_table.a#4, tail: $element_table.b#6
              filter: $greater(Literal(Int64(3)) [INT64], Literal(Int64(0)) [INT64]) [BOOL]
              GraphNodeScan [$element_table.a#4]
                label: (% | !%)
              GraphEdgeScan(Right) [$element_table.e#5]
                label: (% | !%)
                cost: Literal(Int64(1)) [INT64]
              GraphNodeScan [$element_table.b#6]
                label: (% | !%)
          input:
            SingleRowScan
        ProjectScan [$graph_table.x#7]
          x#7 := Literal(Int64(1)) [INT64]
          GraphRefScan [$element_table.a#4, $element_table.e#5, $element_table.b#6]
",
        "the path pattern's WHERE and the edge's COST are the remaining two graph lines a \
         dumped expression hangs off",
    );
}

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
        rejected_against(&catalog(), sql).upstream_string(),
        "ERROR: Not found: Property graph missing"
    );
}

#[test]
fn pattern_validation_keeps_upstreams_messages() {
    assert_outcomes(&[
        (
            "GRAPH g MATCH ((a)){1, 3} RETURN 1 AS x",
            "Minimum path length of a path-primary within a quantified path pattern cannot be 0 at [1:15]",
        ),
        (
            "GRAPH g MATCH ((a)-[e]->(b)){3, 1} RETURN 1 AS x",
            "Invalid ast_lower_quantifier: lower bound cannot be greater than upper bound: 3 > 1 at [1:30]",
        ),
        (
            "GRAPH g MATCH ((a)-[e]->(b)){0} RETURN 1 AS x",
            "Value of upper bound must be greater than zero at [1:30]",
        ),
        (
            "GRAPH g MATCH ((a)-[e]->(b)){0, 3} RETURN 1 AS x",
            "Minimum node count of path pattern cannot be 0 at [1:15]",
        ),
        (
            "GRAPH g MATCH ((a)-[e]->(b)){1,} RETURN 1 AS x",
            "Unbounded quantifier is not supported at [1:29]",
        ),
        (
            "GRAPH g MATCH ((a)-[e]->((x)-[f]->(y)){2}){2, 3} RETURN 1 AS x",
            "Nested quantifiers are not allowed at [1:15]",
        ),
        (
            "SELECT * FROM GRAPH_TABLE(g MATCH ((a)){1, 3} COLUMNS(1 AS x))",
            "Minimum path length of a path-primary within a quantified path pattern cannot be 0 at [1:35]",
        ),
        (
            "GRAPH g MATCH (p=(a)) RETURN 1 AS x",
            "Path variables cannot be assigned on subpaths at [1:16]",
        ),
        (
            "GRAPH g MATCH ANY SHORTEST TRAIL -[e]-> RETURN 1 AS x",
            "Path pattern with path mode and search prefix is not allowed at [1:15]",
        ),
        (
            "GRAPH g MATCH (ANY SHORTEST -[e]->) RETURN 1 AS x",
            "Search prefix is not allowed inside a parenthesized path pattern at [1:15]",
        ),
        (
            "GRAPH g MATCH (a)(ANY SHORTEST -[e]->)(b) RETURN 1 AS x",
            "Path search prefix is not supported in a subpath at [1:19]",
        ),
        (
            "GRAPH g MATCH -[e COST 1]->-[e]-> RETURN 1 AS x",
            "Cannot multiply declare variable that previously defined a cost expression in the \
             same path pattern: e at [1:28]",
        ),
        (
            "GRAPH g MATCH -[e]->-[e COST 1]-> RETURN 1 AS x",
            "Edge cost expression cannot be redefined for variable: e at [1:21]",
        ),
    ]);
}
