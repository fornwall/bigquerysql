use bigquerysql::parse;

/// Upstream's grammar checks the left operand of `IS NULL`, `IS TRUE` and `IS UNKNOWN`, but not
/// that of these.
#[test]
fn a_graph_predicate_takes_a_comparison_as_its_left_operand() {
    for left in [
        "1 IS NULL",
        "1 IS NOT NULL",
        "1 IS TRUE",
        "1 IS FALSE",
        "1 IN (2)",
        "1 NOT IN (2)",
        "1 IN UNNEST([2])",
        "1 IN (SELECT 1)",
        "1 = ANY (2, 3)",
        "'a' LIKE ANY ('b', 'c')",
        "1 IS UNKNOWN",
        "1 IS LABELED M",
    ] {
        for predicate in ["SOURCE OF e", "DESTINATION OF e", "LABELED M"] {
            for is in ["IS", "IS NOT"] {
                parse(&format!("SELECT {left} {is} {predicate}")).unwrap();
            }
        }
    }
}
