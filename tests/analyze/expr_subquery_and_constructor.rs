use super::resolved;

#[test]
fn a_correlated_subquery_lists_the_columns_it_reads_from_outside() {
    assert!(!resolved("SELECT (SELECT Key FROM KeyValue) FROM t").contains("parameter_list"));

    let twice = resolved("SELECT (SELECT Key + Key) FROM KeyValue");
    assert_eq!(twice.matches("parameter_list: KeyValue.Key#1\n").count(), 1);

    // The inner subquery reads `kv.Key` two levels out, so its own list marks it correlated.
    let nested =
        resolved("SELECT (SELECT (SELECT a.x + kv.Key FROM t b) FROM t a) FROM KeyValue kv");
    assert_eq!(nested.matches("parameter_list:").count(), 2);
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1\n"),
        "{nested}"
    );
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1 (correlated), t.x#3\n"),
        "{nested}"
    );
}
