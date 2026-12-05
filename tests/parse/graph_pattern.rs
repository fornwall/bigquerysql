use crate::stack_budget::on_the_parser_stack_budget;
use crate::support::{assert_parses, parses_clones_and_dumps, renders_and_drops_on_a_small_stack};
use bigquerysql::parse;

#[test]
fn the_path_pattern_prefixes_quantifiers_and_traversal_hints_parse() {
    assert_parses(&[
        "GRAPH g MATCH p = (a)-(b) RETURN *",
        "GRAPH g MATCH (p = (a)-(b)) RETURN *",
        "GRAPH g MATCH p = ANY SHORTEST TRAIL PATHS (a)-(b) RETURN *",
        "GRAPH g MATCH ANY (a)-(b) RETURN *",
        "GRAPH g MATCH ALL (a)-(b) RETURN *",
        "GRAPH g MATCH ANY SHORTEST (a)-(b) RETURN *",
        "GRAPH g MATCH ANY CHEAPEST (a)-(b) RETURN *",
        "GRAPH g MATCH ALL SHORTEST (a)-(b) RETURN *",
        "GRAPH g MATCH ALL CHEAPEST (a)-(b) RETURN *",
        "GRAPH g MATCH ANY 3 (a)-(b) RETURN *",
        "GRAPH g MATCH SHORTEST 4 -[b]-> RETURN *",
        "GRAPH g MATCH SHORTEST 0x45 -[b]-> RETURN *",
        "GRAPH g MATCH CHEAPEST @p1 -[b]-> RETURN *",
        "GRAPH g MATCH CHEAPEST ? -[b]-> RETURN *",
        "GRAPH g MATCH SHORTEST @@my.system.var -[b]-> RETURN *",
        "GRAPH g MATCH WALK (a)-(b) RETURN *",
        "GRAPH g MATCH TRAIL (a)-(b) RETURN *",
        "GRAPH g MATCH SIMPLE (a)-(b) RETURN *",
        "GRAPH g MATCH ACYCLIC (a)-(b) RETURN *",
        "GRAPH g MATCH PATH (a)-(b) RETURN *",
        "GRAPH g MATCH WALK PATHS (a)-(b) RETURN *",
        "GRAPH g MATCH ((a)-(b)) RETURN *",
        "GRAPH g MATCH ((a)-(b) WHERE a.x) RETURN *",
        "GRAPH g MATCH (-[e]->) RETURN *",
        "GRAPH g MATCH (TRAIL (a)-(b)) RETURN *",
        "GRAPH g MATCH (((((a))))) RETURN *",
        "GRAPH g MATCH (((a) WHERE x) WHERE y) RETURN *",
        "GRAPH g MATCH (a)-[e]->{1,3}(b) RETURN *",
        "GRAPH g MATCH (a)-[e]->{2}(b) RETURN *",
        "GRAPH g MATCH -[e]->{1,} RETURN *",
        "GRAPH g MATCH -[e]->{,3} RETURN *",
        "GRAPH g MATCH -[e]->{,} RETURN *",
        "GRAPH g MATCH -[e]->{@lo,@hi} RETURN *",
        "GRAPH g MATCH ((a)-(b))* RETURN *",
        "GRAPH g MATCH ((a)-(b))+ RETURN *",
        "GRAPH g MATCH ((a)-(b)){3} RETURN *",
        "GRAPH g MATCH (a) @{k=1} -[e]-> (b) RETURN *",
        "GRAPH g MATCH -[e]-> @{k=1} (b) RETURN *",
        "GRAPH g MATCH (a) @{k=1} (b) RETURN *",
        "GRAPH g MATCH ((a)) @{k=1} ((b)) RETURN *",
        "GRAPH g MATCH -[e]->{1,3} @{k=1} -[f]->{1,3} RETURN *",
        "GRAPH g MATCH (a), @{k=1} (b) RETURN *",
        "GRAPH g MATCH (a), @{k=1} TRAIL ((b)) RETURN *",
    ]);
}

#[test]
fn a_long_graph_pattern_parses_clones_compares_renders_and_drops() {
    fn long_graph_chains(n: usize) -> Vec<String> {
        vec![
            format!("GRAPH g MATCH (a){} RETURN *", "-(a)".repeat(n)),
            format!("GRAPH g MATCH (a){} RETURN *", ", (a)".repeat(n)),
            format!("GRAPH g RETURN 1 AS x{}", " NEXT RETURN 1 AS x".repeat(n)),
            format!("GRAPH g MATCH (a IS L{}) RETURN *", "|L".repeat(n)),
            format!("GRAPH g INSERT (a){}", "-[e]->(a)".repeat(n)),
            format!("GRAPH g INSERT (a){}", ", (a)".repeat(n)),
        ]
    }

    for sql in long_graph_chains(50_000) {
        parse(&sql).expect("a long graph chain parses");
    }

    let plain: Vec<_> = long_graph_chains(5_000)
        .iter()
        .map(|sql| parses_clones_and_dumps(sql, 5_000))
        .collect();
    renders_and_drops_on_a_small_stack(plain, 5_000, false);
}

#[test]
fn deeply_nested_graph_patterns_hit_the_recursion_guard_rather_than_the_stack() {
    on_the_parser_stack_budget(|| {
        for sql in [
            format!(
                "GRAPH g MATCH {}-{} RETURN *",
                "(".repeat(5_000),
                ")".repeat(5_000)
            ),
            format!("GRAPH g MATCH (a IS {}L) RETURN *", "!".repeat(5_000)),
            format!(
                "GRAPH g MATCH (a IS {}L{}) RETURN *",
                "(".repeat(5_000),
                ")".repeat(5_000)
            ),
        ] {
            let error = parse(&sql).expect_err("nesting past the guard is refused");
            assert!(
                error.to_string().contains("nests deeper than"),
                "expected the recursion guard, got {error}"
            );
        }
    });
}
