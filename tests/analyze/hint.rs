use super::resolved;

#[test]
fn an_analytic_calls_hint_is_dropped() {
    let dump = resolved("SELECT SUM(x) @{a=1} OVER () FROM t");
    assert!(!dump.contains("hints"), "{dump}");
}
