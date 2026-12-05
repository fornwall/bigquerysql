use super::{
    analyzed, assert_analysis_messages, assert_upstream_replies,
    assert_upstream_replies_with_evidence, catalog, err,
};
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
fn a_value_tables_using_exclusions_survive_the_remap_pipe_distinct_makes() {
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
        ["b", "c", "d"],
        "USING keeps the joined-away field out of each side's star expansion"
    );
    assert_eq!(
        output_names(&format!("{joined} |> DISTINCT |> SELECT *")),
        ["b", "c", "d"],
        "DISTINCT rebuilds every name over a fresh grouping column, and a value table's USING \
         exclusions are part of what it rebuilds: drop them and the later star re-expands the \
         joined-away `b` once per side. The service accepts this query outright, dry run 2026-08-03"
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

#[test]
fn join_using_quotes_the_key_only_where_upstream_calls_to_identifier_literal() {
    let cases = [
        (
            "SELECT 1 FROM (SELECT 1 AS x) a JOIN (SELECT 2 AS y) b USING (`a b`)",
            "Column a b in USING clause not found on left side of join at [1:63]",
            "resolver_query.cc ResolveColumnInUsing, the !name_found arm: streams `key_name` \
             raw, no ToIdentifierLiteral, so the key is unquoted however it was spelled",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS `a b`) k JOIN (SELECT * FROM (SELECT 1 AS `a b`) p, \
             (SELECT 2 AS `a b`) q) r USING (`a b`)",
            "Column a b in USING clause is ambiguous on right side of join at [1:112]",
            "resolver_query.cc ResolveColumnInUsing, the NameTarget::AMBIGUOUS arm: streams \
             `key_name` raw, no ToIdentifierLiteral",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) `a b` JOIN (SELECT 2 AS `a b`) t USING (`a b`)",
            "Name a b in USING clause is a table alias, not a column name, on left side of join \
             at [1:71]",
            "resolver_query.cc ResolveColumnInUsing, the NameTarget::RANGE_VARIABLE non-value-table \
             arm: streams `key_name` raw, no ToIdentifierLiteral",
        ),
        (
            "SELECT 1 FROM (SELECT [1] AS `a b`) x JOIN (SELECT [2] AS `a b`) y USING (`a b`)",
            "Column '`a b`' in USING has types that do not support equality comparison: \
             ARRAY<INT64> at [1:75]",
            "resolver_query.cc ResolveUsing, the Equivalent() arm: ToIdentifierLiteral(key_name) \
             inside single quotes, so a key needing backquotes carries them",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS `a b`) x JOIN (SELECT \"z\" AS `a b`) y USING (`a b`)",
            "Column '`a b`' in USING has incompatible types that cannot be directly compared \
             using equality on either side of the join: INT64 and STRING at [1:73]",
            "resolver_query.cc ResolveUsing, the incompatible-types arm: \
             ToIdentifierLiteral(key_name) inside single quotes",
        ),
    ];
    for (sql, service_reply, upstream_site) in cases {
        let (message, bracketed) = service_reply
            .rsplit_once(" at ")
            .expect("every recorded reply is positioned");
        let position = bracketed
            .strip_prefix('[')
            .and_then(|inside| inside.strip_suffix(']'))
            .expect(
                "a recorded reply keeps the service's own `at [L:C]` spelling, brackets included",
            );
        let expected = format!("ERROR: {message} [at {position}]");
        assert_eq!(
            err(sql).upstream_string(),
            expected,
            "the reply is real BigQuery's, dry run 2026-07-31, through scripts/bq_oracle.py, \
             recorded byte for byte. Two of these five sentences quote the key — the \
             `Column '…' in USING has …types` pair, which upstream builds with \
             ToIdentifierLiteral — and the other three stream it raw, so which is which is \
             upstream's choice per call site, not a rule about USING: {upstream_site}. \
             Query: {sql}"
        );
    }
}

#[test]
fn join_using_words_an_equality_failure_the_same_on_both_join_shapes() {
    assert_upstream_replies_with_evidence(
        &[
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
        ],
        "three claims, and every sentence here is a dry run of 2026-07-31 against \
         bigquerytest-503519. One: an array-scan USING resolves its equality through the same \
         implementation as a plain one, so both shapes word a failure identically. Two: the \
         arm is chosen by type *equivalence*, so two structs differing only in field name take \
         the do-not-support-equality sentence and print the left spelling, while structs \
         differing in field type stay incompatible and print both. Three: a backquoted key \
         keeps its backquotes inside the single quotes.",
    );
}

#[test]
fn stacked_on_clauses_before_an_unqualified_join_reject_its_condition_the_same_way() {
    assert_analysis_messages(&[
        (
            "SELECT 1 FROM KeyValue kv1 CROSS JOIN KeyValue kv2 ON TRUE",
            "ON clause cannot be used with CROSS JOIN",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             CROSS JOIN KeyValue kv4 ON TRUE",
            "ON clause cannot be used with CROSS JOIN",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 CROSS JOIN KeyValue kv2 USING (Key)",
            "USING clause cannot be used with CROSS JOIN",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             CROSS JOIN KeyValue kv4 USING (Key)",
            "USING clause cannot be used with CROSS JOIN",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 NATURAL JOIN KeyValue kv2 ON TRUE",
            "Natural join not supported",
        ),
        (
            "SELECT 1 FROM KeyValue kv1 JOIN KeyValue kv2 JOIN KeyValue kv3 ON TRUE ON TRUE \
             NATURAL JOIN KeyValue kv4 ON TRUE",
            "Natural join not supported",
        ),
    ]);
}
