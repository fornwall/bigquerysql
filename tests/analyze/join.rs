use super::{analyzed, assert_service_replies, assert_upstream_replies, catalog};
use bigquerysql::analyze;
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable};

#[test]
fn the_join_type_decides_which_conditions_are_legal() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2",
            "ERROR: INNER JOIN must have an immediately following ON or USING clause [at 1:28]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 FULL JOIN KeyValue kv2",
            "ERROR: FULL JOIN must have an immediately following ON or USING clause [at 1:28]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 CROSS JOIN KeyValue kv2 ON TRUE",
            "ERROR: ON clause cannot be used with CROSS JOIN [at 1:52]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 CROSS JOIN KeyValue kv2 USING (Key)",
            "ERROR: USING clause cannot be used with CROSS JOIN [at 1:52]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 NATURAL CROSS JOIN KeyValue kv2",
            "ERROR: NATURAL cannot be used with CROSS JOIN [at 1:28]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 NATURAL JOIN KeyValue kv2 USING (Key)",
            "ERROR: Natural join not supported [at 1:28]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 ON 5",
            "ERROR: JOIN ON clause should return type BOOL, but returns INT64 [at 1:49]",
        ),
    ]);
}

#[test]
fn a_long_from_list_resolves_without_recursing_per_operand() {
    let n = 20_000;
    let operands = (0..n)
        .map(|i| format!("NoColumns t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let stmt = analyze(&format!("SELECT 1 FROM {operands}"), &catalog())
        .expect("a long FROM list resolves")
        .into_statement();
    assert_eq!(
        stmt.descendants()
            .filter(|node| matches!(node, Node::Scan(r::Scan::Join(_))))
            .count(),
        n - 1,
        "one JoinScan per comma in the FROM list"
    );
    drop(stmt);

    let short = (0..2_000)
        .map(|i| format!("NoColumns t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let dump = analyze(&format!("SELECT 1 FROM {short}"), &catalog())
        .expect("a long FROM list resolves")
        .into_statement()
        .debug_string();
    assert_eq!(dump.matches("JoinScan").count(), 1_999);
}

#[test]
fn pipe_distinct_keeps_a_value_tables_using_exclusions() {
    let output_names = |sql: &str| {
        let r::Statement::Query(query) = analyzed(sql) else {
            panic!("{sql} is a query statement")
        };
        query
            .output_columns
            .into_iter()
            .map(|out| out.name.to_string())
            .collect::<Vec<_>>()
    };
    let joined = "FROM UNNEST([STRUCT(1 AS b, 2 AS c)]) x \
                  JOIN UNNEST([STRUCT(1 AS b, 3 AS d)]) y USING (b)";
    assert_eq!(
        output_names(&format!("{joined} |> SELECT *")),
        ["b", "c", "d"]
    );
    // DISTINCT rebuilds every name over fresh grouping columns; without the USING exclusions
    // the star would expand `b` once per side.
    assert_eq!(
        output_names(&format!("{joined} |> DISTINCT |> SELECT *")),
        ["b", "c", "d"]
    );
}

#[test]
fn join_using_reports_each_side_and_type_failure_at_the_identifier() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM KeyValue JOIN t USING (Key)",
            "ERROR: Column Key in USING clause not found on right side of join [at 1:38]",
        ),
        (
            "SELECT 1 FROM t JOIN KeyValue USING (Key)",
            "ERROR: Column Key in USING clause not found on left side of join [at 1:38]",
        ),
        (
            "SELECT 1 FROM dup a JOIN dup b USING (c)",
            "ERROR: Column c in USING clause is ambiguous on left side of join [at 1:39]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 USING (kv1)",
            "ERROR: Name kv1 in USING clause is a table alias, not a column name, on left side of join [at 1:53]",
        ),
        (
            "SELECT 1 FROM (SELECT Key AS k FROM KeyValue) a JOIN \
             (SELECT Value AS k FROM KeyValue) b USING (k)",
            "ERROR: Column 'k' in USING has incompatible types that cannot be directly compared \
             using equality on either side of the join: INT64 and STRING [at 1:97]",
        ),
        (
            "SELECT 1 FROM KeyValue x JOIN KeyValue x USING (nope)",
            "ERROR: Column nope in USING clause not found on left side of join [at 1:49]",
        ),
        (
            "SELECT 1 FROM KeyValue x JOIN KeyValue x USING (Key)",
            "ERROR: Duplicate table alias x in the same FROM clause [at 1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([STRUCT(1 AS b)]) x \
             JOIN UNNEST([STRUCT(2 AS b)]) x USING (b)",
            "ERROR: Duplicate table alias x in the same FROM clause [at 1:74]",
        ),
    ]);
}

// Upstream quotes the key with ToIdentifierLiteral only in the two `Column '...' in USING has
// ... types` sentences; the others print it raw.
#[test]
fn join_using_quotes_the_key_only_in_the_type_sentences() {
    assert_service_replies(&[
        (
            "SELECT 1 FROM (SELECT 1 AS x) a JOIN (SELECT 2 AS y) b USING (`a b`)",
            "Column a b in USING clause not found on left side of join at [1:63]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS `a b`) k JOIN (SELECT * FROM (SELECT 1 AS `a b`) p, \
             (SELECT 2 AS `a b`) q) r USING (`a b`)",
            "Column a b in USING clause is ambiguous on right side of join at [1:112]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) `a b` JOIN (SELECT 2 AS `a b`) t USING (`a b`)",
            "Name a b in USING clause is a table alias, not a column name, on left side of join \
             at [1:71]",
        ),
        (
            "SELECT 1 FROM (SELECT [1] AS `a b`) x JOIN (SELECT [2] AS `a b`) y USING (`a b`)",
            "Column '`a b`' in USING has types that do not support equality comparison: \
             ARRAY<INT64> at [1:75]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS `a b`) x JOIN (SELECT \"z\" AS `a b`) y USING (`a b`)",
            "Column '`a b`' in USING has incompatible types that cannot be directly compared \
             using equality on either side of the join: INT64 and STRING at [1:73]",
        ),
    ]);
}

// An array-scan USING words an equality failure as a plain one does. The sentence follows type
// equivalence: structs differing only in field names do not support equality and print the left
// spelling; structs differing in field types are incompatible and print both.
#[test]
fn join_using_words_an_equality_failure_alike_on_both_join_shapes() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM (SELECT [true] AS k) a JOIN (SELECT [false] AS k) b USING (k)",
            "ERROR: Column 'k' in USING has types that do not support equality comparison: \
                 ARRAY<BOOL> [at 1:74]",
        ),
        (
            "SELECT 1 FROM (SELECT [true] AS k) a \
                 JOIN UNNEST([STRUCT([false] AS k)]) u USING (k)",
            "ERROR: Column 'k' in USING has types that do not support equality comparison: \
                 ARRAY<BOOL> [at 1:83]",
        ),
        (
            "SELECT 1 FROM (SELECT 'x' AS k) a JOIN UNNEST([STRUCT(2 AS k)]) u USING (k)",
            "ERROR: Column 'k' in USING has incompatible types that cannot be directly compared \
                 using equality on either side of the join: STRING and INT64 [at 1:74]",
        ),
        (
            "SELECT 1 FROM (SELECT STRUCT([1] AS a) AS k) x \
                 JOIN (SELECT STRUCT([2] AS b) AS k) y USING (k)",
            "ERROR: Column 'k' in USING has types that do not support equality comparison: \
                 STRUCT<a ARRAY<INT64>> [at 1:93]",
        ),
        (
            "SELECT 1 FROM (SELECT STRUCT([1] AS a) AS k) x \
                 JOIN UNNEST([STRUCT(STRUCT([2] AS b) AS k)]) y USING (k)",
            "ERROR: Column 'k' in USING has types that do not support equality comparison: \
                 STRUCT<a ARRAY<INT64>> [at 1:102]",
        ),
        (
            "SELECT 1 FROM (SELECT STRUCT('x' AS a) AS k) x \
                 JOIN (SELECT STRUCT(2 AS b) AS k) y USING (k)",
            "ERROR: Column 'k' in USING has incompatible types that cannot be directly compared \
                 using equality on either side of the join: STRUCT<a STRING> and STRUCT<b INT64> \
                 [at 1:91]",
        ),
        (
            "SELECT 1 FROM (SELECT [true] AS `a b`) a JOIN (SELECT [false] AS `a b`) b \
                 USING (`a b`)",
            "ERROR: Column '`a b`' in USING has types that do not support equality comparison: \
                 ARRAY<BOOL> [at 1:82]",
        ),
        (
            "SELECT 1 FROM (SELECT 'x' AS `a b`) a JOIN (SELECT 2 AS `a b`) b USING (`a b`)",
            "ERROR: Column '`a b`' in USING has incompatible types that cannot be directly \
                 compared using equality on either side of the join: STRING and INT64 [at 1:73]",
        ),
        (
            "SELECT 1 FROM (SELECT [true] AS `a b`) a \
                 JOIN UNNEST([STRUCT([false] AS `a b`)]) u USING (`a b`)",
            "ERROR: Column '`a b`' in USING has types that do not support equality comparison: \
                 ARRAY<BOOL> [at 1:91]",
        ),
    ]);
}

#[test]
fn stacked_on_clauses_leave_a_later_join_its_own_condition_check() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             CROSS JOIN KeyValue kv4 ON TRUE",
            "ERROR: ON clause cannot be used with CROSS JOIN [at 1:104]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             CROSS JOIN KeyValue kv4 USING (Key)",
            "ERROR: USING clause cannot be used with CROSS JOIN [at 1:104]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 NATURAL JOIN KeyValue kv2 ON TRUE",
            "ERROR: Natural join not supported [at 1:28]",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             NATURAL JOIN KeyValue kv4 ON TRUE",
            "ERROR: Natural join not supported [at 1:80]",
        ),
    ]);
}
