use super::{err, resolved};
use bigquerysql::AnalysisKind;

#[test]
fn graph_resolution_keeps_advanced_frontiers_explicit() {
    for sql in [
        "GRAPH g MATCH (n) RETURN 1 AS x",
        "GRAPH g RETURN 1 AS x NEXT RETURN 2 AS y",
        "GRAPH g MATCH (a)-[e]->{1,3}(b) RETURN 1 AS x",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(1 AS one))",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n) RETURN 1 AS one) gt",
    ] {
        let _ = resolved(sql);
    }

    let _ = resolved("GRAPH g MATCH p = (a)-[e]->(b) RETURN PATH_LENGTH(p) AS n");

    let unbounded = err("GRAPH g MATCH (a)-[e]->{1,}(b) RETURN 1 AS x");
    assert_eq!(
        unbounded.upstream_string(),
        "ERROR: Unbounded quantifier is not supported [at 1:24]"
    );

    for mode in ["WALK", "TRAIL", "ACYCLIC"] {
        let _ = resolved(&format!("GRAPH g MATCH {mode} (a)-[e]->(b) RETURN 1 AS x"));
    }
    let simple = err("GRAPH g MATCH SIMPLE (a)-[e]->(b) RETURN 1 AS x");
    assert_eq!(
        simple.upstream_string(),
        "ERROR: SIMPLE path mode not supported",
        "the one path mode of the four the service declines, and unpositioned; \
         smallquery-spectests' graph/match.yml measures this reply and the other three modes"
    );
    let nested = err("GRAPH g MATCH TRAIL (SIMPLE (a)-[e]->(b)) RETURN 1 AS x");
    assert_eq!(
        nested.upstream_string(),
        "ERROR: SIMPLE path mode not supported",
        "the refusal is over every path pattern the statement holds rather than its outermost \
         one, which graph/match.yml measures as well"
    );

    let insert = err("GRAPH g INSERT (n:Person {id: 1})");
    assert_eq!(
        insert.upstream_string(),
        "ERROR: Graph INSERT is not supported [at 1:9]"
    );
    assert_eq!(
        insert.analysis_kind(),
        Some(AnalysisKind::FeatureNotEnabled)
    );

    let missing = err("GRAPH absent INSERT (n:Person {id: 1})");
    assert_eq!(
        missing.upstream_string(),
        "ERROR: Not found: Property graph absent"
    );
    assert_eq!(
        missing.analysis_kind(),
        Some(AnalysisKind::PropertyGraphNotFound)
    );
}
