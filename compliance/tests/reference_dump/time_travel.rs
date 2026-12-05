use super::upstream;

#[test]
fn snapshot_literals_keep_the_upstream_type_explicitness_and_scan_alias() {
    for (expression, explicit) in [
        (
            "TIMESTAMP '2026-09-15 00:00:00+00'",
            ", has_explicit_type=TRUE",
        ),
        ("'2026-09-15 00:00:00+00'", ""),
    ] {
        let tree = upstream(&format!(
            "SELECT x FROM t AS historical FOR SYSTEM_TIME AS OF {expression}"
        ));
        assert!(tree.contains("+-for_system_time_expr="), "{tree}");
        assert!(
            tree.contains(&format!(
                "+-Literal(type=TIMESTAMP, value=2026-09-15 00:00:00+00{explicit})"
            )),
            "{tree}"
        );
        assert!(tree.contains("+-alias=\"historical\""), "{tree}");
    }
}

#[test]
fn sampling_preserves_the_snapshot_inside_its_table_scan() {
    let tree = upstream(
        "SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() TABLESAMPLE SYSTEM (10 PERCENT)",
    );
    assert!(tree.contains("SampleScan"), "{tree}");
    assert!(tree.contains("+-for_system_time_expr="), "{tree}");
    assert!(
        tree.contains("FunctionCall(GoogleSQL:current_timestamp() -> TIMESTAMP)"),
        "{tree}"
    );
}
