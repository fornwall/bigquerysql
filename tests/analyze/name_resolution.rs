use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_upstream_replies, catalog, resolved,
};
use bigquerysql::analyze;

#[test]
fn an_unresolvable_name_or_expression_is_refused_at_its_position() {
    assert_upstream_replies(&[
        (
            "SELECT x FROM missing",
            "ERROR: Table not found: missing [at 1:15]",
        ),
        (
            "SELECT nope FROM t",
            "ERROR: Unrecognized name: nope [at 1:8]",
        ),
        (
            "SELECT 1 + label FROM t",
            "ERROR: No matching signature for operator +\n  \
             Argument types: INT64, STRING\n  \
             Signature: INT64 + INT64\n    \
             Argument 2: Unable to coerce type STRING to expected type INT64\n  \
             Signature: FLOAT64 + FLOAT64\n    \
             Argument 2: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: NUMERIC + NUMERIC\n    \
             Argument 2: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: BIGNUMERIC + BIGNUMERIC\n    \
             Argument 2: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: DATE + INT64\n    \
             Argument 1: Unable to coerce type INT64 to expected type DATE\n  \
             Signature: INT64 + DATE\n    \
             Argument 2: Unable to coerce type STRING to expected type DATE\n  \
             Signature: TIMESTAMP + INTERVAL\n    \
             Argument 1: Unable to coerce type INT64 to expected type TIMESTAMP\n  \
             Signature: INTERVAL + TIMESTAMP\n    \
             Argument 1: Unable to coerce type INT64 to expected type INTERVAL\n  \
             Signature: DATE + INTERVAL\n    \
             Argument 1: Unable to coerce type INT64 to expected type DATE\n  \
             Signature: INTERVAL + DATE\n    \
             Argument 1: Unable to coerce type INT64 to expected type INTERVAL\n  \
             Signature: DATETIME + INTERVAL\n    \
             Argument 1: Unable to coerce type INT64 to expected type DATETIME\n  \
             Signature: INTERVAL + DATETIME\n    \
             Argument 1: Unable to coerce type INT64 to expected type INTERVAL\n  \
             Signature: INTERVAL + INTERVAL\n    \
             Argument 1: Unable to coerce type INT64 to expected type INTERVAL [at 1:8]",
        ),
        (
            "SELECT 1 + 'a'",
            "ERROR: Could not cast literal \"a\" to type DATE [at 1:12]",
        ),
        (
            "SELECT x FROM t WHERE x",
            "ERROR: WHERE clause should return type BOOL, but returns INT64 [at 1:23]",
        ),
        (
            "SELECT *",
            "ERROR: SELECT * must have a FROM clause [at 1:8]",
        ),
    ]);
}

#[test]
fn a_dashed_table_name_resolves_as_the_qualified_path_it_spells() {
    assert_upstream_replies(&[(
        "SELECT `my-project`.x FROM my-project.ds.t",
        "ERROR: Unrecognized name: `my-project` [at 1:8]",
    )]);
}

#[test]
fn a_qualified_column_is_named_by_its_last_identifier() {
    assert_eq!(
        resolved("SELECT t.x FROM t").trim_end(),
        resolved("SELECT x FROM t").trim_end(),
    );
}

#[test]
fn a_from_alias_replaces_the_table_name_in_scope() {
    assert_upstream_replies(&[
        (
            "SELECT t.x FROM t AS t1",
            "ERROR: Unrecognized name: t [at 1:8]",
        ),
        (
            "SELECT label.field FROM t",
            "ERROR: Cannot access field field on a value with type STRING [at 1:14]",
        ),
    ]);
}

#[test]
fn a_query_without_from_refuses_the_clauses_that_read_rows() {
    assert_upstream_replies(&[
        (
            "SELECT 1 WHERE true",
            "ERROR: Query without FROM clause cannot have a WHERE clause [at 1:10]",
        ),
        (
            "SELECT 1 AS x ORDER BY x",
            "ERROR: Query without FROM clause cannot have an ORDER BY clause [at 1:15]",
        ),
        (
            "SELECT 1 WINDOW w AS ()",
            "ERROR: Query without FROM clause cannot have a WINDOW clause [at 1:10]",
        ),
        (
            "SELECT 1 QUALIFY true",
            "ERROR: Query without FROM clause cannot have a QUALIFY clause [at 1:10]",
        ),
    ]);
    assert!(resolved("SELECT 1 FROM UNNEST([1]) AS x WINDOW w AS ()").contains("ArrayScan"));
}

#[test]
fn a_not_found_name_suggests_a_close_one() {
    assert_upstream_replies(&[
        (
            "SELECT key2 FROM (SELECT 1 AS key1)",
            "ERROR: Unrecognized name: key2; Did you mean key1? [at 1:8]",
        ),
        (
            "SELECT key2 FROM (SELECT 1 AS key1) t",
            "ERROR: Unrecognized name: key2; Did you mean key1? [at 1:8]",
        ),
    ]);
}

#[test]
fn a_range_variable_outranks_a_column_of_the_same_name() {
    assert_upstream_replies(&[(
        "SELECT st.a FROM nested st",
        "ERROR: Name a not found inside st [at 1:11]",
    )]);
}

#[test]
fn a_bare_range_variable_is_the_rows_struct_over_the_columns_it_names() {
    for (sql, want) in [
        ("SELECT t FROM (SELECT 1) AS t", "STRUCT<INT64>"),
        ("SELECT t FROM AllPseudoColumns t", "STRUCT<>"),
        ("SELECT t FROM NoColumns t", "STRUCT<>"),
        (
            "SELECT t FROM PassthroughTableWithPseudoColumn t",
            "STRUCT<b INT64>",
        ),
        (
            "SELECT t FROM DuplicateColumns t",
            "STRUCT<DuplicateColumn INT32, DuplicateColumn STRING>",
        ),
        (
            "SELECT t FROM KeyValue t, t t2",
            "STRUCT<Key INT64, Value STRING>",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(&format!("[{want}]")), "for `{sql}`:\n{dump}");
    }
}

// BigQuery refuses a bare range variable after grouping even with every column grouped.
#[test]
fn a_bare_range_variable_is_unreachable_after_grouping() {
    assert_upstream_replies(&[
        (
            "SELECT kv FROM KeyValue kv GROUP BY Key, Value",
            "ERROR: SELECT list expression references table alias kv which is neither grouped \
                 nor aggregated [at 1:8]",
        ),
        (
            "SELECT COUNT(*) FROM KeyValue kv GROUP BY Key HAVING kv IS NOT NULL",
            "ERROR: HAVING clause expression references table alias kv which is neither grouped \
                 nor aggregated [at 1:54]",
        ),
        (
            "SELECT COUNT(*) FROM KeyValue kv GROUP BY Key ORDER BY kv",
            "ERROR: ORDER BY clause expression references table alias kv which is neither \
                 grouped nor aggregated [at 1:56]",
        ),
    ]);
    // A value table's range variable survives when its one column is a key, a qualified name is a
    // plain grouped column, and a dot-star over the alias is not lost to its own query's grouping.
    for sql in [
        "SELECT m FROM UNNEST([1, 2, 3]) m GROUP BY m",
        "SELECT kv.Key FROM KeyValue kv GROUP BY kv.Key",
        "SELECT kv.* FROM KeyValue kv GROUP BY Key, Value",
        "SELECT kv.* FROM KeyValue kv GROUP BY kv.Key, kv.Value",
    ] {
        let dump = resolved(sql);
        assert!(dump.contains("AggregateScan"), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn a_pattern_variable_is_never_the_row_it_stands_for() {
    let clause = |measures: &str, define: &str| {
        format!(
            "SELECT * FROM KeyValue MATCH_RECOGNIZE( ORDER BY Key MEASURES {measures} AS m \
             PATTERN ( a+ ) DEFINE a AS {define} )"
        )
    };
    assert_upstream_replies(&[
        (
            clause("MAX(a)", "Key > 0"),
            "ERROR: Pattern variable a cannot be used as a value table [at 1:67]",
        ),
        (
            clause("FIRST(a)", "Key > 0"),
            "ERROR: Pattern variable a cannot be used as a value table [at 1:69]",
        ),
        (
            clause("a", "Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:63]",
        ),
        (
            clause("a.Key", "Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:63]",
        ),
        (
            clause("1", "a IS NULL"),
            "ERROR: Cannot access columns through pattern variables. [at 1:97]",
        ),
        (
            clause("1", "a.Key > 0"),
            "ERROR: Cannot access columns through pattern variables. [at 1:97]",
        ),
        (
            clause("1", "PREV(a) IS NULL"),
            "ERROR: Cannot access columns through pattern variables. [at 1:102]",
        ),
        (clause("MAX(a.Key)", "Key > 0"), ACCEPTED_OUTRIGHT),
    ]);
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
    assert_upstream_replies(&[(
        "SELECT (SELECT KeyValue.Key FROM (SELECT 1 AS KeyValue)) FROM KeyValue",
        "ERROR: Cannot access field Key on a value with type INT64 [at 1:25]",
    )]);

    let dump = resolved("SELECT (SELECT Value FROM (SELECT 1 AS Value)) FROM KeyValue Value");
    assert!(!dump.contains("parameter_list"), "{dump}");
    assert!(dump.contains("Value#3 := Literal(Int64(1))"), "{dump}");

    let correlated = resolved("SELECT (SELECT T.x FROM KeyValue) FROM (SELECT 1 x, 2 y) T");
    assert!(correlated.contains("parameter_list: T.x#1"), "{correlated}");
}

#[test]
fn an_enclosing_querys_alias_is_not_a_duplicate_table_alias() {
    let dump = resolved("SELECT (SELECT 1 FROM KeyValue x, t y, KeyValue w) FROM KeyValue w");
    assert_eq!(dump.matches("JoinScan(INNER)").count(), 2, "{dump}");

    assert_upstream_replies(&[(
        "SELECT 1 FROM KeyValue w, t w",
        "ERROR: Duplicate table alias w in the same FROM clause [at 1:29]",
    )]);
}

#[test]
fn a_with_entrys_body_cannot_reach_the_enclosing_query() {
    assert_upstream_replies(&[(
        "select (WITH q AS (select T.x) select * from q) from (select 1 x, 2 y) T",
        "ERROR: Unrecognized name: T [at 1:27]",
    )]);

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

    let computed = resolved("SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY (a)");
    assert!(computed.contains("group_by: a#4 := $add("), "{computed}");
}

#[test]
fn a_parenthesized_grouping_or_ordering_item_is_located_at_the_item() {
    assert_upstream_replies(&[
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY ('a')",
            "ERROR: Cannot GROUP BY literal values [at 1:46]",
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY 'a'",
            "ERROR: Cannot GROUP BY literal values [at 1:45]",
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (5)",
            "ERROR: GROUP BY is out of SELECT column number range: 5 [at 1:46]",
        ),
        (
            "SELECT Key, COUNT(*) AS c FROM KeyValue GROUP BY (c)",
            "ERROR: Column c contains an aggregation function, which is not allowed in GROUP BY \
             [at 1:51]",
        ),
        (
            "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY (a.b)",
            "ERROR: Cannot GROUP BY field references from SELECT list alias a [at 1:58]",
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY ('a')",
            "ERROR: Cannot ORDER BY literal values [at 1:60]",
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY 'a'",
            "ERROR: Cannot ORDER BY literal values [at 1:60]",
        ),
    ]);
    let dump = resolved("SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY (2)");
    assert!(
        dump.contains("order_by: ColumnRef($aggregate.$agg1#3)"),
        "{dump}"
    );
}

#[test]
fn a_computed_select_alias_is_readable_inside_an_aggregate_in_having_and_order_by() {
    for sql in [
        "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a HAVING SUM(a) > 5",
        "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a ORDER BY SUM(a)",
    ] {
        let dump = resolved(sql);
        for want in [
            "group_by: a#5 := ColumnRef($pre_groupby.a#4)",
            "$agg2#6 := sum(ColumnRef($pre_groupby.a#4) [INT64])",
            "a#4 := $add(ColumnRef(KeyValue.Key#1) [INT64], Literal(Int64(1))",
        ] {
            assert!(dump.contains(want), "for `{sql}`:\n{dump}");
        }
    }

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

#[test]
fn a_duplicated_select_alias_is_ambiguous_inside_an_aggregates_arguments() {
    assert_upstream_replies(&[
        (
            "select count(Key) as b, Key as b from KeyValue group by Key having sum(b) > 5",
            "ERROR: Column name b is ambiguous [at 1:72]",
        ),
        (
            "select Key as b, count(Key) as b from KeyValue group by Key having sum(b) > 5",
            "ERROR: Column name b is ambiguous [at 1:72]",
        ),
        (
            "select sum(Key) as b, count(Key) as b from KeyValue having sum(b) > 5",
            "ERROR: Column name b is ambiguous [at 1:64]",
        ),
    ]);
}

// Accepted by BigQuery, though GoogleSQL's reference configuration refuses them.
#[test]
fn bignumeric_values_and_qualify_are_accepted() {
    assert_service_replies(&[
        ("SELECT CAST(1 AS BIGNUMERIC)", ACCEPTED_OUTRIGHT),
        ("SELECT BIGNUMERIC '1'", ACCEPTED_OUTRIGHT),
        (
            "SELECT SAFE_ADD(BIGNUMERIC '1', BIGNUMERIC '2')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT CAST(BIGNUMERIC '1e30' AS NUMERIC)",
            ACCEPTED_OUTRIGHT,
        ),
        ("CREATE TABLE ds.bn (x BIGNUMERIC)", ACCEPTED_OUTRIGHT),
        (
            "SELECT x FROM UNNEST([1,2,3]) AS x QUALIFY ROW_NUMBER() OVER (ORDER BY x) = 1",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}
