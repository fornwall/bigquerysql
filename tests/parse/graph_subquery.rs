use crate::support::assert_parses;

#[test]
fn every_graph_subquery_the_parser_accepts() {
    assert_parses(&[
        "GRAPH aml MATCH (n) RETURN ARRAY { RETURN 1 AS one } AS a",
        "GRAPH aml MATCH (n) RETURN VALUE { GRAPH fin RETURN 1 AS one } AS a",
        "GRAPH aml MATCH (n) RETURN VALUE @{h=1} { RETURN 1 AS one } AS a",
        "GRAPH aml MATCH (n) RETURN EXISTS { RETURN 1 AS one } AS a",
        "GRAPH aml MATCH (n) WHERE n.x IN { MATCH (m) RETURN m.x } RETURN 1 AS a",
        "GRAPH aml MATCH (n) WHERE n.x IN { GRAPH fin RETURN 1 AS one } RETURN 1 AS a",
        "GRAPH aml RETURN EXISTS { MATCH (a) RETURN 1 AS one NEXT RETURN 2 AS two } AS e",
        "GRAPH aml RETURN EXISTS { MATCH (a) RETURN * UNION ALL MATCH (b) RETURN * } AS e",
        "GRAPH aml RETURN ARRAY { RETURN ARRAY { RETURN 1 AS one } AS a } AS b",
        "GRAPH aml RETURN EXISTS { graph = (m) } AS e",
        "GRAPH aml RETURN EXISTS { match = (m) } AS e",
        "GRAPH my.graph.name MATCH (n) FILTER EXISTS {cost = (n cost 12)} RETURN 1 as col",
        "GRAPH my.graph.name MATCH (n) FILTER EXISTS {-[cost]-} RETURN 1 as col",
        "SELECT v {a: 1}",
        "SELECT {a: 1}",
        "SELECT {VALUE {a: 1}}",
        "SELECT VALUE { MATCH (a) RETURN a }",
        "SELECT VALUE {GRAPH g MATCH (a) RETURN a}",
        "SELECT VALUE {RETURN 1}",
        "SELECT ARRAY { MATCH (a) RETURN a }",
        "SELECT ARRAY {GRAPH g MATCH (a) RETURN a}",
        "SELECT 1 IN { MATCH (a) RETURN a }",
        "SELECT 1 IN {RETURN 1}",
        "SELECT EXISTS { MATCH (a) RETURN a }",
    ]);
}
