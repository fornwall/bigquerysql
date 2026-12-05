use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_analysis_error, assert_resolves, assert_service_replies,
    assert_service_replies_with_evidence, assert_well_formed, catalog, err, resolved,
};
use bigquerysql::Error;
use bigquerysql::analyze;

#[test]
fn composite_comparison_keeps_arrays_out_and_struct_equality_in() {
    assert_analysis_error(&[
        "SELECT arr = arr FROM nested",
        "SELECT st < st FROM nested",
        "SELECT arr BETWEEN arr AND arr FROM nested",
        "SELECT arr IN (arr) FROM nested",
        "SELECT NULLIF(arr, arr) FROM nested",
    ]);
    assert_resolves(&[
        "SELECT st = st FROM nested",
        "SELECT st IN (st) FROM nested",
        "SELECT CASE st WHEN st THEN 1 END FROM nested",
        "SELECT STRUCT(STRUCT(1 AS i) AS s, 2 AS b) = STRUCT(STRUCT(1 AS i), 2)",
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT arr IS DISTINCT FROM arr FROM nested",
                "IS DISTINCT FROM can't be used with arguments of type ARRAY",
            ),
            (
                "SELECT st IS NOT DISTINCT FROM st FROM nested",
                "IS NOT DISTINCT FROM can't be used with arguments of type STRUCT",
            ),
        ],
        "the refusal is BigQuery's own unpositioned one, whose wording the live service gave \
         for the same shapes (dry runs 2026-08-01): `SELECT [1] IS DISTINCT FROM [2]` answers \
         `IS DISTINCT FROM can't be used with arguments of type ARRAY` and `SELECT STRUCT(1 AS \
         a) IS NOT DISTINCT FROM NULL` answers the STRUCT spelling",
    );
    assert!(
        resolved("SELECT IF(true, STRUCT(1 AS a), STRUCT(1.5 AS a))").contains(
            "if(Literal(Bool(true)) [BOOL], Literal(Struct([Float64(1.0)])) [STRUCT<a FLOAT64>], \
             Literal(Struct([Float64(1.5)])) [STRUCT<a FLOAT64>]) [STRUCT<a FLOAT64>]"
        )
    );
    assert_analysis_error(&[
        "SELECT arr IS DISTINCT FROM label FROM nested",
        "SELECT COALESCE(arr, [1.5]) FROM nested",
    ]);

    assert!(
        resolved(
            "SELECT IF(true, CAST(NULL AS STRUCT<a INT64>), \
             CAST(NULL AS STRUCT<A INT64>))"
        )
        .contains("[STRUCT<a INT64>]")
    );

    assert!(
        resolved("SELECT arr IS NULL FROM nested")
            .contains("$is_null(ColumnRef(nested.arr#1) [ARRAY<INT64>]) [BOOL]")
    );
    assert!(
        resolved("SELECT st IS NOT NULL FROM nested").contains("$is_null(ColumnRef(nested.st#2)")
    );
    for sql in [
        "SELECT COALESCE(arr, 1) FROM nested",
        "SELECT COALESCE(st, (1, 2, 3)) FROM nested",
    ] {
        let e = err(sql);
        let Error::Analysis { message, .. } = &e else {
            panic!("{sql}: {e:?}");
        };
        assert!(
            message.starts_with("No matching signature for function COALESCE\n"),
            "{sql}: {message}"
        );
        assert!(
            message.contains("Unable to find common supertype for templated argument"),
            "{sql}: {message}"
        );
    }
}

#[test]
fn a_set_operation_column_passes_upstreams_grouping_gate() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT CAST(NULL AS GEOGRAPHY) UNION DISTINCT SELECT CAST(NULL AS GEOGRAPHY)",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: GEOGRAPHY at [1:47]",
            ),
            (
                "SELECT JSON '1' UNION DISTINCT SELECT JSON '2'",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: JSON at [1:32]",
            ),
            (
                "SELECT CAST(NULL AS ARRAY<GEOGRAPHY>) UNION DISTINCT \
                 SELECT CAST(NULL AS ARRAY<GEOGRAPHY>)",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: ARRAY containing GEOGRAPHY at [1:54]",
            ),
            (
                "SELECT CAST(NULL AS ARRAY<JSON>) UNION DISTINCT SELECT CAST(NULL AS ARRAY<JSON>)",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: ARRAY containing JSON at [1:49]",
            ),
            (
                "SELECT CAST(NULL AS STRUCT<g GEOGRAPHY>) UNION DISTINCT \
                 SELECT CAST(NULL AS STRUCT<g GEOGRAPHY>)",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: STRUCT containing GEOGRAPHY at [1:57]",
            ),
            (
                "SELECT CAST(NULL AS ARRAY<STRUCT<g GEOGRAPHY>>) UNION DISTINCT \
                 SELECT CAST(NULL AS ARRAY<STRUCT<g GEOGRAPHY>>)",
                "Column 1 in UNION DISTINCT has type that does not support set operation \
                 comparisons: ARRAY containing GEOGRAPHY at [1:64]",
            ),
            (
                "SELECT 1 AS a, CAST(NULL AS GEOGRAPHY) AS b UNION DISTINCT \
                 SELECT 2 AS a, CAST(NULL AS GEOGRAPHY) AS b",
                "Column 2 in UNION DISTINCT has type that does not support set operation \
                 comparisons: GEOGRAPHY at [1:60]",
            ),
            (
                "SELECT CAST(NULL AS GEOGRAPHY) AS x UNION DISTINCT BY NAME \
                 SELECT CAST(NULL AS GEOGRAPHY) AS x",
                "Column x in UNION DISTINCT has type that does not support set operation \
                 comparisons: GEOGRAPHY at [1:60]",
            ),
            (
                "SELECT CAST(NULL AS GEOGRAPHY) EXCEPT ALL SELECT CAST(NULL AS GEOGRAPHY)",
                "Column 1 in EXCEPT ALL has type that does not support set operation comparisons: \
                 GEOGRAPHY at [1:43]",
            ),
        ],
        "every operation but UNION ALL needs a supertype that supports grouping. Each reply \
         above is the live service's for that exact statement (dry runs 2026-08-01) — \
         including the EXCEPT ALL row, which shows this resolver gate outranking BigQuery's \
         own `EXCEPT ALL is not supported` refusal",
    );
    analyzed("SELECT CAST(NULL AS GEOGRAPHY) UNION ALL SELECT CAST(NULL AS GEOGRAPHY)");
}

#[test]
fn a_composite_set_operation_column_is_bigquerys_own_unpositioned_refusal() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT [1] UNION DISTINCT SELECT [2]",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT STRUCT(1 AS a) UNION DISTINCT SELECT STRUCT(2 AS a)",
                "Type STRUCT is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT [STRUCT(1 AS a)] UNION DISTINCT SELECT [STRUCT(2 AS a)]",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT STRUCT([1] AS a) UNION DISTINCT SELECT STRUCT([2] AS a)",
                "Type STRUCT is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT [1] EXCEPT DISTINCT SELECT [2]",
                "Type ARRAY is not supported in INTERSECT DISTINCT or EXCEPT DISTINCT operation",
            ),
            (
                "SELECT STRUCT(1 AS a) INTERSECT DISTINCT SELECT STRUCT(2 AS a)",
                "Type STRUCT is not supported in INTERSECT DISTINCT or EXCEPT DISTINCT operation",
            ),
            (
                "SELECT [1] AS x UNION DISTINCT BY NAME SELECT [2] AS x",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT [1] AS a, STRUCT(1 AS x) AS b UNION DISTINCT \
                 SELECT [2] AS a, STRUCT(2 AS x) AS b",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT STRUCT(1 AS x) AS a, [1] AS b UNION DISTINCT \
                 SELECT STRUCT(2 AS x) AS a, [2] AS b",
                "Type STRUCT is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT COUNT(*) FROM (SELECT [CAST('nan' AS FLOAT64)] AS x UNION DISTINCT \
                 SELECT [CAST('nan' AS FLOAT64)])",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT EXISTS(SELECT [1] INTERSECT DISTINCT SELECT [1])",
                "Type ARRAY is not supported in INTERSECT DISTINCT or EXCEPT DISTINCT operation",
            ),
        ],
        "the resolver accepts all of these — ARRAY and STRUCT support grouping under \
         BigQuery's feature set — and the refusal is BigQuery's own post-resolver one, \
         unpositioned, naming the first offending column's outer kind and nothing else. Every \
         reply above is the live service's for that exact statement (dry runs 2026-08-01)",
    );
    assert_resolves(&[
        "SELECT [1] UNION ALL SELECT [2]",
        "SELECT STRUCT(1 AS a) UNION ALL SELECT STRUCT(2 AS a)",
        "SELECT [1] AS x UNION ALL BY NAME SELECT [2] AS x",
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT [1] EXCEPT ALL SELECT [2]",
                "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
            ),
            (
                "SELECT STRUCT(1 AS a) INTERSECT ALL SELECT STRUCT(2 AS a)",
                "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
            ),
        ],
        "the ALL-quantifier refusal is reached first, so the composite one never states a \
         phrase for EXCEPT ALL or INTERSECT ALL (dry runs 2026-08-01)",
    );
}

#[test]
fn a_case_value_operand_must_support_equality() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT CASE [1] WHEN [1] THEN 1 END",
                "Argument 1 to CASE must support equality; Type ARRAY<INT64> does not at [1:13]",
            ),
            (
                "SELECT CASE [1] WHEN [1] THEN 1 ELSE 2 END",
                "Argument 1 to CASE must support equality; Type ARRAY<INT64> does not at [1:13]",
            ),
            (
                "SELECT CASE CAST(NULL AS GEOGRAPHY) WHEN CAST(NULL AS GEOGRAPHY) THEN 1 END",
                "Argument 1 to CASE must support equality; Type GEOGRAPHY does not at [1:13]",
            ),
            (
                "SELECT CASE CAST(NULL AS JSON) WHEN CAST(NULL AS JSON) THEN 1 END",
                "Argument 1 to CASE must support equality; Type JSON does not at [1:13]",
            ),
            (
                "SELECT CASE CAST(NULL AS ARRAY<GEOGRAPHY>) WHEN CAST(NULL AS ARRAY<GEOGRAPHY>) \
                 THEN 1 END",
                "Argument 1 to CASE must support equality; Type ARRAY<GEOGRAPHY> does not at [1:13]",
            ),
        ],
        "the value operand must support equality, so the position is that operand and the \
         spelling is the short type name. Each reply is the live service's for that exact \
         statement (dry runs 2026-08-01)",
    );
    analyzed("SELECT CASE STRUCT(1 AS a) WHEN STRUCT(1 AS a) THEN 1 END");
}

#[test]
fn a_window_partition_by_a_composite_column_is_bigquerys_own_refusal() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT [1] AS x)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT [STRUCT(1 AS a)] AS x)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY s) FROM UNNEST([STRUCT(1 AS a)]) s",
                "Partitioning by expressions of type STRUCT is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x ORDER BY y) FROM (SELECT [1] AS x, 1 AS y)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER w FROM (SELECT [1] AS x) WINDOW w AS (PARTITION BY x)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT x FROM (SELECT [1] AS x) QUALIFY COUNT(*) OVER (PARTITION BY x) > 0",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT ARRAY(SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT [1] AS x))",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x, y) FROM (SELECT 1 AS x, [1] AS y)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT * FROM (SELECT [1] AS x, 1 AS y) MATCH_RECOGNIZE (PARTITION BY x \
                 ORDER BY y MEASURES 1 AS m PATTERN (a) DEFINE a AS true)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT * FROM (SELECT STRUCT(1 AS a) AS x, 1 AS y) MATCH_RECOGNIZE (PARTITION BY x \
                 ORDER BY y MEASURES 1 AS m PATTERN (a) DEFINE a AS true)",
                "Partitioning by expressions of type STRUCT is unsupported",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT [1.0] AS x)",
                "Partitioning by expressions of type ARRAY containing FLOAT64 is not allowed \
                 at [1:36]",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT CAST(NULL AS \
                 STRUCT<g GEOGRAPHY>) AS x)",
                "Partitioning by expressions of type STRUCT containing GEOGRAPHY is not allowed \
                 at [1:36]",
            ),
        ],
        "two layers again: the last two rows are the positioned partitioning gate, which an \
         ARRAY or STRUCT of partitionable elements passes, and the rest are BigQuery's own \
         unpositioned refusal of the composite kinds it lets through — the two spellings \
         differ, `is unsupported` against `is not allowed`. The rows after the plain `OVER \
         (PARTITION BY ...)` ones are the other slots that refusal reaches: a named window, \
         QUALIFY, a subquery, a second partitioning expression (the service names the \
         *offending* one) and MATCH_RECOGNIZE. Each reply is the live service's for that exact \
         statement (dry runs 2026-08-01)",
    );
    analyzed("SELECT COUNT(*) OVER (ORDER BY x) FROM (SELECT 1 AS x)");
    analyzed("SELECT 1 FROM (SELECT [1] AS x) WINDOW w AS (PARTITION BY x)");
}

#[test]
fn select_distinct_and_group_by_admit_arrays_and_structs() {
    assert_resolves(&[
        "SELECT DISTINCT x FROM (SELECT [1] AS x)",
        "SELECT DISTINCT x FROM (SELECT STRUCT(1 AS a) AS x)",
        "SELECT DISTINCT x FROM (SELECT [STRUCT(1 AS a)] AS x)",
        "SELECT DISTINCT st FROM nested",
        "SELECT DISTINCT arr FROM nested",
        "SELECT x FROM (SELECT [1] AS x) GROUP BY x",
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT DISTINCT x FROM (SELECT CAST(NULL AS GEOGRAPHY) AS x)",
                "Column x of type GEOGRAPHY cannot be used in SELECT DISTINCT at [1:17]",
            ),
            (
                "SELECT DISTINCT x FROM (SELECT CAST(NULL AS ARRAY<GEOGRAPHY>) AS x)",
                "Column x of type ARRAY containing GEOGRAPHY cannot be used in SELECT DISTINCT \
                 at [1:17]",
            ),
        ],
        "SELECT DISTINCT is the grouping gate and nothing more: the service accepts `SELECT \
         DISTINCT s FROM UNNEST([STRUCT(1 AS x)]) AS s` outright, so a composite of groupable \
         parts is no reason to refuse. The two above it does refuse, with these words at \
         [1:17] (dry runs 2026-08-01) — the select-list item",
    );
}

#[test]
fn the_composite_grouping_refusals_stand_in_the_measured_order() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT COLLATE('a','binary') AS c, ([1] IS DISTINCT FROM [2]) AS b",
                "Collation 'binary' in collate function is not supported.",
            ),
            (
                "SELECT COUNT(DISTINCT x) AS n, ([1] IS DISTINCT FROM [2]) AS b \
                 FROM (SELECT [1] AS x)",
                "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            ),
            (
                "SELECT ([1] IS DISTINCT FROM [2]) AS b, COUNT(DISTINCT x) AS n \
                 FROM (SELECT [1] AS x)",
                "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            ),
            (
                "SELECT SAFE.SUM(y), ([1] IS DISTINCT FROM [2]) FROM (SELECT 1 AS y)",
                "SAFE is unsupported with aggregate function sum",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x), ([1] IS DISTINCT FROM [2]) \
                 FROM (SELECT [1] AS x)",
                "IS DISTINCT FROM can't be used with arguments of type ARRAY",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT y) OVER (PARTITION BY x) FROM (SELECT 1 AS y, [1] AS x)",
                "Partitioning by expressions of type ARRAY is unsupported",
            ),
            (
                "SELECT * FROM (SELECT [1] AS x) t TABLESAMPLE RESERVOIR (1 ROWS) \
                 WHERE ([1] IS DISTINCT FROM [2])",
                "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, \
                 ARRAY_IS_DISTINCT([STRUCT(1 AS b)]) AS d FROM UNNEST([1, 2]) x",
                "NULLS LAST not supported with ascending sort order in aggregate functions.",
            ),
        ],
        "these are the orderings a flat sequence of whole-tree passes can express, each the \
         live service's answer to that exact statement (dry runs 2026-08-01 and 2026-08-07): \
         both violations sit in one query block, so the winner is a rule priority rather than \
         a position in the tree",
    );
}

#[test]
fn the_innermost_query_blocks_violation_is_the_services_answer_and_not_this_passs() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT COLLATE('a','binary') AS c FROM (SELECT [1] AS x UNION DISTINCT \
                 SELECT [2])",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
            (
                "SELECT ([1] IS DISTINCT FROM [2]) AS b FROM (SELECT COUNT(DISTINCT z) AS n \
                 FROM (SELECT [1] AS z))",
                "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            ),
            (
                "SELECT COUNT(*) OVER (PARTITION BY x) FROM (SELECT [1] AS x), \
                 (SELECT COUNT(DISTINCT z) AS n FROM (SELECT [1] AS z))",
                "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            ),
            (
                "SELECT * FROM (SELECT [1] AS x UNION DISTINCT SELECT [2]) \
                 TABLESAMPLE RESERVOIR (1 ROWS)",
                "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
            ),
            (
                "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS y \
                 FROM (SELECT [1] AS x UNION DISTINCT SELECT [2])",
                "Type ARRAY is not supported in UNION DISTINCT operation",
            ),
        ],
        "the service's answer to that exact statement (dry runs 2026-08-01 and 2026-08-02), \
         and this pass's too. The first three are the innermost block's violation; the fourth \
         is the counter-example that keeps `innermost` from being a rule to implement — \
         TABLESAMPLE sits in the *outer* block and still wins",
    );

    for (sql, service, ours) in [
        (
            "SELECT [1] AS x FROM (SELECT COLLATE('a','binary') AS c) UNION DISTINCT \
             SELECT [2] AS x",
            "Collation 'binary' in collate function is not supported.",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
        (
            "SELECT [1] AS x FROM (SELECT COUNT(DISTINCT z) AS n FROM (SELECT [1] AS z)) \
             UNION DISTINCT SELECT [2] AS x",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
        (
            "SELECT COUNT(DISTINCT x) AS n FROM (SELECT [1] AS x), \
             (SELECT ([1] IS DISTINCT FROM [2]) AS b)",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "SELECT COUNT(DISTINCT y) FROM (SELECT [1] AS y), \
             (SELECT COUNT(*) OVER (PARTITION BY z) AS c FROM (SELECT [1] AS z))",
            "Partitioning by expressions of type ARRAY is unsupported",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "SELECT COLLATE('a','binary') AS c FROM (SELECT COUNT(*) OVER (PARTITION BY x) \
             AS n FROM (SELECT [1] AS x))",
            "Partitioning by expressions of type ARRAY is unsupported",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a, [1] AS b \
             UNION DISTINCT SELECT true AS a, [2] AS b",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS y \
             FROM (SELECT COLLATE('a','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, [STRUCT(1 AS b)] AS c \
             FROM UNNEST([1, 2]) x UNION DISTINCT SELECT [1], [STRUCT(2 AS b)]",
            "NULLS LAST not supported with ascending sort order in aggregate functions.",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
    ] {
        let got = err(sql).bigquery_string();
        assert_ne!(
            service, ours,
            "a row here claims a divergence, so the two answers must differ: {sql}"
        );
        assert_eq!(
            got, ours,
            "the service answers `{service}` here — the *innermost* query block's violation, \
             whichever family it belongs to (dry runs 2026-08-01, 2026-08-02 and 2026-08-07) — and \
             this port answers `{ours}`, the first rule `product/post_resolver/validate` reaches. \
             Both reject, and no reordering of whole-tree passes closes it: the same two families \
             swap places when their depths swap. Closing it needs `validate` to run per query \
             block. {sql}"
        );
    }
}

#[test]
fn the_array_is_distinct_element_types_split_into_two_refusal_families() {
    const UNGROUPABLE: &str = "ARRAY_IS_DISTINCT cannot be used on argument of type";
    const NO_GROUPING: &str = "because the array's element type does not support grouping";
    const UNSUPPORTED: &str = "is not supported by ARRAY_IS_DISTINCT function.";
    let ungroupable = |spelled: &str, column: u32| {
        format!("{UNGROUPABLE} {spelled} {NO_GROUPING} at [1:{column}]")
    };
    let unsupported = |spelled: &str| format!("Type {spelled} {UNSUPPORTED}");
    #[rustfmt::skip]
    assert_service_replies(&[
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BOOL>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRING>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BYTES>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<NUMERIC>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BIGNUMERIC>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<DATE>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<DATETIME>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<TIME>))", ACCEPTED_OUTRIGHT),
        ("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<TIMESTAMP>))", ACCEPTED_OUTRIGHT),
    ]);
    for (sql, spelled) in [
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            "ARRAY<DOUBLE>",
        ),
        ("SELECT ARRAY_IS_DISTINCT([1.0])", "ARRAY<DOUBLE>"),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INTERVAL>))",
            "ARRAY<INTERVAL>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([INTERVAL 1 DAY])",
            "ARRAY<INTERVAL>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>))",
            "ARRAY<STRUCT<x INT64>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x FLOAT64>>))",
            "ARRAY<STRUCT<x DOUBLE>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<i INTERVAL>>))",
            "ARRAY<STRUCT<i INTERVAL>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<a ARRAY<INT64>>>))",
            "ARRAY<STRUCT<a ARRAY<INT64>>>",
        ),
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            unsupported(spelled),
            "an unpositioned sentence, so BigQuery's own post-resolver validator and not a \
             resolver gate: it spells the type the internal way (DOUBLE, not FLOAT64) and names \
             the whole array rather than the element. Dry runs 2026-07-28 and 2026-08-02 against \
             bigquerytest-503519. {sql}"
        );
    }
    for (sql, spelled) in [
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>))",
            "ARRAY<GEOGRAPHY>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<JSON>))",
            "ARRAY<JSON>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<g GEOGRAPHY>>))",
            "ARRAY<STRUCT<g GEOGRAPHY>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<j JSON>>))",
            "ARRAY<STRUCT<j JSON>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<s STRUCT<g GEOGRAPHY>>>))",
            "ARRAY<STRUCT<s STRUCT<g GEOGRAPHY>>>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<a ARRAY<GEOGRAPHY>>>))",
            "ARRAY<STRUCT<a ARRAY<GEOGRAPHY>>>",
        ),
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            ungroupable(spelled, 8),
            "a positioned sentence, so a resolver gate `analyzer/` owns: an element type that does \
             not support grouping outranks the unpositioned rule even where both apply, which is \
             what the two STRUCT rows measure. Dry runs 2026-07-28 and 2026-08-02. {sql}"
        );
    }
    assert_eq!(
        err(
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>)), \
             ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>))"
        )
        .bigquery_string(),
        ungroupable("ARRAY<GEOGRAPHY>", 65),
        "the second select item's resolver gate, not the first item's unpositioned refusal: every \
         positioned gate in the statement runs before the post-resolver pass does, whatever order \
         the items are written in. Dry run 2026-08-02",
    );
    assert_eq!(
        err("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)), \
             ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>))")
        .bigquery_string(),
        ungroupable("ARRAY<GEOGRAPHY>", 8),
        "the same pair written the other way round answers the same gate at the other \
         position. Dry run 2026-08-02",
    );
    assert_eq!(
        err("SELECT ARRAY_IS_DISTINCT(range_arr) FROM RangeArrayTable").bigquery_string(),
        "Array of element type RANGE is not supported by ARRAY_IS_DISTINCT",
        "a RANGE element gets its own unpositioned sentence, which names the element rather than \
         the array, spells it unparameterised, and ends without a full stop. Measured as `SELECT \
         ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<RANGE<DATE>>))` -> `Array of element type RANGE is \
         not supported by ARRAY_IS_DISTINCT` (dry run 2026-08-02); a catalog column stands in for \
         the cast because `ARRAY<RANGE<DATE>>` is not a type name this port writes yet",
    );
    assert_eq!(
        err("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT32>))").bigquery_string(),
        "Type not found: FLOAT32 at [1:45]",
        "why the refused set has a FLOAT64 arm and no FLOAT32 one: BigQuery has no such type \
         name (dry run 2026-08-02), so no expression of the dialect this port implements can \
         reach that arm and nothing could measure what the service would say about it",
    );
    assert_eq!(
        err("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<ARRAY<INT64>>))").bigquery_string(),
        "Arrays of arrays are not supported at [1:39]",
        "the other element type the rule never meets, refused while the type is being built \
         rather than by either family. Dry run 2026-08-02",
    );
    for sql in [
        "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
         (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)))",
        "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
         (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>)))",
        "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
         (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INTERVAL>)))",
        "CREATE TABLE FUNCTION sq_scratch.zz_aid_tf() AS SELECT \
         ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
    ] {
        let stmt = analyze(sql, &catalog())
            .unwrap_or_else(|e| {
                panic!(
                    "a function body carries the unpositioned refusal no further than a stored \
                     view body does: dry runs 2026-08-02 accept all four outright, while `CREATE \
                     FUNCTION sq_scratch.zz_aid_f() AS (ARRAY_IS_DISTINCT(CAST(NULL AS \
                     ARRAY<GEOGRAPHY>)))` still answers the positioned grouping gate at [1:43]. \
                     `{sql}` answered {e}"
                )
            })
            .into_statement();
        assert_well_formed(sql, &stmt);
    }
}
