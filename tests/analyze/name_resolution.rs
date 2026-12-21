use super::{catalog, resolved};
use bigquerysql::analyze;

#[test]
fn a_qualified_column_is_named_by_its_last_identifier() {
    assert_eq!(
        resolved("SELECT t.x FROM t").trim_end(),
        resolved("SELECT x FROM t").trim_end(),
    );
}

#[test]
fn a_subquery_alias_is_a_range_variable_and_an_unaliased_subquery_is_not() {
    assert_eq!(
        resolved("SELECT t.a FROM (SELECT 1 AS a) t"),
        resolved("SELECT a FROM (SELECT 1 AS a) t"),
    );
    resolved("SELECT 1 FROM (SELECT 1 AS a), (SELECT 2 AS b)");
}

#[test]
fn a_table_subquery_discards_its_order() {
    let ordered = |sql: &str| match analyze(sql, &catalog())
        .expect("should analyze")
        .into_statement()
    {
        bigquerysql::resolved::Statement::Query(q) => q.query.is_ordered(),
        other => panic!("expected a query statement, got {other:?}"),
    };
    assert!(ordered("SELECT Key FROM KeyValue ORDER BY Key"));
    assert!(ordered("SELECT Key FROM KeyValue ORDER BY Key LIMIT 1"));
    assert!(!ordered(
        "SELECT 1 FROM (SELECT Key FROM KeyValue ORDER BY Key)"
    ));
    assert!(!ordered(
        "SELECT 1 FROM (SELECT Key FROM KeyValue ORDER BY Key LIMIT 1)"
    ));
}

#[test]
fn a_locally_claimed_name_never_reaches_the_enclosing_querys_range_variables() {
    let dump = resolved("SELECT (SELECT Value FROM (SELECT 1 AS Value)) FROM KeyValue Value");
    assert!(!dump.contains("parameter_list"), "{dump}");
    assert!(dump.contains("Value#3 := Literal(Int64(1))"), "{dump}");
}

#[test]
fn an_enclosing_querys_alias_is_not_a_duplicate_table_alias() {
    let dump = resolved("SELECT (SELECT 1 FROM KeyValue x, t y, KeyValue w) FROM KeyValue w");
    assert_eq!(dump.matches("JoinScan(INNER)").count(), 2, "{dump}");
}

#[test]
fn a_with_entrys_body_cannot_reach_the_enclosing_query() {
    let dump =
        resolved("select (WITH q AS (select 1 z) select z + T.x from q) from (select 1 x, 2 y) T");
    assert!(dump.contains("parameter_list: T.x#1"), "{dump}");
}

#[test]
fn an_order_by_after_a_set_operation_sees_the_enclosing_query() {
    let dump =
        resolved("SELECT (SELECT 1 a UNION ALL SELECT 2 ORDER BY Key LIMIT 1) FROM KeyValue");
    assert!(dump.contains("parameter_list: KeyValue.Key#1"), "{dump}");
    assert!(
        dump.contains("$orderbycol1#6 := ColumnRef(KeyValue.Key#1, correlated)"),
        "{dump}"
    );
    let local = resolved("SELECT (SELECT 1 a UNION ALL SELECT 2 ORDER BY a LIMIT 1) FROM KeyValue");
    assert!(!local.contains("parameter_list"), "{local}");
}

#[test]
fn a_bare_correlated_column_is_not_recomputed() {
    let grouped = resolved(
        "SELECT (SELECT o.x AS c FROM KeyValue GROUP BY c ORDER BY o.x LIMIT 1) \
         FROM (SELECT 1 AS x) o",
    );
    assert!(!grouped.contains("$pre_groupby"), "{grouped}");
    assert!(
        grouped.contains("group_by: c#4 := ColumnRef(o.x#1, correlated)"),
        "{grouped}"
    );

    let analytic = resolved(
        "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM KeyValue LIMIT 1) \
         FROM (SELECT 1 AS x) o",
    );
    assert!(!analytic.contains("$partitionby"), "{analytic}");
    assert!(analytic.contains("parameter_list: o.x#1"), "{analytic}");
    assert!(analytic.contains("group PARTITION BY o.x#1"), "{analytic}");

    // Grouping by a correlated column groups by the reference itself, and the body keeps reading
    // that reference rather than the new key, as upstream does.
    let correlated_key = resolved(
        "SELECT ARRAY(SELECT o.x + 1 FROM (SELECT 1) GROUP BY o.x) FROM (SELECT 1 AS x) o",
    );
    assert!(
        correlated_key.contains("group_by: x#3 := ColumnRef(o.x#1, correlated)")
            && correlated_key.contains("$col1#4 := $add(ColumnRef(o.x#1, correlated)"),
        "{correlated_key}"
    );
}

#[test]
fn a_parenthesized_group_by_item_matches_a_select_alias() {
    let dump = resolved("SELECT Value AS x, COUNT(*) AS c FROM KeyValue GROUP BY (x), Value");
    assert_eq!(dump.matches("group_by:").count(), 1, "{dump}");
    assert!(
        dump.contains("x#4 := ColumnRef(KeyValue.Value#2)"),
        "{dump}"
    );
}

#[test]
fn a_computed_select_alias_is_readable_inside_an_aggregate_in_having_and_order_by() {
    let passthrough =
        resolved("SELECT Key AS a, COUNT(*) AS c FROM KeyValue GROUP BY a HAVING SUM(a) > 5");
    assert!(!passthrough.contains("$pre_groupby"), "{passthrough}");
    assert!(
        passthrough.contains("$agg2#5 := sum(ColumnRef(KeyValue.Key#1) [INT64])"),
        "{passthrough}"
    );

    let ungated = resolved("SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a");
    assert!(!ungated.contains("$pre_groupby"), "{ungated}");
    assert!(ungated.contains("group_by: a#4 := $add("), "{ungated}");

    let internal = resolved("SELECT Key+1, COUNT(*) AS c FROM KeyValue GROUP BY 1 ORDER BY c");
    assert!(!internal.contains("$pre_groupby"), "{internal}");
    assert!(
        internal.contains("group_by: $col1#4 := $add("),
        "{internal}"
    );
}

#[test]
fn a_group_by_expression_reuses_the_column_the_precompute_already_built() {
    let dump =
        resolved("SELECT x + x AS c FROM (SELECT 1 AS x, 2 AS y) T GROUP BY x + x ORDER BY 1 DESC");
    assert!(
        dump.contains("group_by: $groupbycol1#") && dump.contains("ColumnRef($pre_groupby.c#"),
        "{dump}"
    );
    assert_eq!(dump.matches("$add(").count(), 1, "{dump}");
}
