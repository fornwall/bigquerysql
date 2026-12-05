use super::{
    ACCEPTED_OUTRIGHT, assert_analysis_error, assert_diverging_replies, assert_resolves,
    assert_service_replies, err, resolved,
};

#[test]
fn composite_comparison_keeps_arrays_out_and_struct_equality_in() {
    assert_analysis_error(&[
        "SELECT arr = arr FROM nested",
        "SELECT st < st FROM nested",
        "SELECT arr BETWEEN arr AND arr FROM nested",
        "SELECT arr IN (arr) FROM nested",
        "SELECT NULLIF(arr, arr) FROM nested",
        "SELECT arr IS DISTINCT FROM label FROM nested",
        "SELECT COALESCE(arr, [1.5]) FROM nested",
    ]);
    assert_resolves(&[
        "SELECT st = st FROM nested",
        "SELECT st IN (st) FROM nested",
        "SELECT CASE st WHEN st THEN 1 END FROM nested",
        "SELECT STRUCT(STRUCT(1 AS i) AS s, 2 AS b) = STRUCT(STRUCT(1 AS i), 2)",
    ]);
    assert_service_replies(&[
        (
            "SELECT arr IS DISTINCT FROM arr FROM nested",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        (
            "SELECT st IS NOT DISTINCT FROM st FROM nested",
            "IS NOT DISTINCT FROM can't be used with arguments of type STRUCT",
        ),
    ]);
    assert!(
        resolved("SELECT IF(true, STRUCT(1 AS a), STRUCT(1.5 AS a))").contains(
            "if(Literal(Bool(true)) [BOOL], Literal(Struct([Float64(1.0)])) [STRUCT<a FLOAT64>], \
             Literal(Struct([Float64(1.5)])) [STRUCT<a FLOAT64>]) [STRUCT<a FLOAT64>]"
        )
    );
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
        assert_analysis_error(&[sql]);
        let message = err(sql).message().to_string();
        assert!(
            message.starts_with("No matching signature for function COALESCE\n")
                && message.contains("Unable to find common supertype for templated argument"),
            "for `{sql}`: {message}"
        );
    }
}

#[test]
fn a_set_operation_column_must_support_grouping() {
    // every operation but UNION ALL; the EXCEPT ALL row outranks `EXCEPT ALL is not supported`
    assert_service_replies(&[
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
    ]);
    assert_resolves(&["SELECT CAST(NULL AS GEOGRAPHY) UNION ALL SELECT CAST(NULL AS GEOGRAPHY)"]);
}

#[test]
fn a_composite_set_operation_column_is_refused_unpositioned() {
    // the resolver accepts these; BigQuery's post-resolver refusal names the first offending
    // column's outer kind, and the ALL-quantifier refusal answers before it
    assert_service_replies(&[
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
        (
            "SELECT [1] EXCEPT ALL SELECT [2]",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "SELECT STRUCT(1 AS a) INTERSECT ALL SELECT STRUCT(2 AS a)",
            "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
        ),
    ]);
    assert_resolves(&[
        "SELECT [1] UNION ALL SELECT [2]",
        "SELECT STRUCT(1 AS a) UNION ALL SELECT STRUCT(2 AS a)",
        "SELECT [1] AS x UNION ALL BY NAME SELECT [2] AS x",
    ]);
}

#[test]
fn a_case_value_operand_must_support_equality() {
    assert_service_replies(&[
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
    ]);
    assert_resolves(&["SELECT CASE STRUCT(1 AS a) WHEN STRUCT(1 AS a) THEN 1 END"]);
}

#[test]
fn partitioning_by_a_composite_column_is_refused() {
    // the positioned resolver gate (the last two rows) lets an ARRAY or STRUCT of partitionable
    // elements through to BigQuery's own unpositioned refusal, which names the offending expression
    assert_service_replies(&[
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
    ]);
    assert_resolves(&[
        "SELECT COUNT(*) OVER (ORDER BY x) FROM (SELECT 1 AS x)",
        "SELECT 1 FROM (SELECT [1] AS x) WINDOW w AS (PARTITION BY x)",
    ]);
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
    assert_service_replies(&[
        (
            "SELECT DISTINCT s FROM UNNEST([STRUCT(1 AS x)]) AS s",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT DISTINCT x FROM (SELECT CAST(NULL AS GEOGRAPHY) AS x)",
            "Column x of type GEOGRAPHY cannot be used in SELECT DISTINCT at [1:17]",
        ),
        (
            "SELECT DISTINCT x FROM (SELECT CAST(NULL AS ARRAY<GEOGRAPHY>) AS x)",
            "Column x of type ARRAY containing GEOGRAPHY cannot be used in SELECT DISTINCT \
                 at [1:17]",
        ),
    ]);
}

#[test]
fn the_composite_grouping_refusals_stand_in_the_measured_order() {
    // both violations sit in one query block, so a rule priority picks the winner
    assert_service_replies(&[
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
    ]);
}

#[test]
fn nested_query_block_violations_answer_by_rule_priority() {
    // BigQuery answers the innermost query block's violation, except that TABLESAMPLE in an
    // outer block still wins. Whole-tree passes cannot express that: the same two families swap
    // places when their depths swap, so closing the divergences needs per-query-block validation
    assert_service_replies(&[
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
    ]);
    assert_diverging_replies(&[
        (
            "SELECT [1] AS x FROM (SELECT COLLATE('a','binary') AS c) UNION DISTINCT \
             SELECT [2] AS x",
            "Type ARRAY is not supported in UNION DISTINCT operation",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT [1] AS x FROM (SELECT COUNT(DISTINCT z) AS n FROM (SELECT [1] AS z)) \
             UNION DISTINCT SELECT [2] AS x",
            "Type ARRAY is not supported in UNION DISTINCT operation",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "SELECT COUNT(DISTINCT x) AS n FROM (SELECT [1] AS x), \
             (SELECT ([1] IS DISTINCT FROM [2]) AS b)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        (
            "SELECT COUNT(DISTINCT y) FROM (SELECT [1] AS y), \
             (SELECT COUNT(*) OVER (PARTITION BY z) AS c FROM (SELECT [1] AS z))",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
            "Partitioning by expressions of type ARRAY is unsupported",
        ),
        (
            "SELECT COLLATE('a','binary') AS c FROM (SELECT COUNT(*) OVER (PARTITION BY x) \
             AS n FROM (SELECT [1] AS x))",
            "Collation 'binary' in collate function is not supported.",
            "Partitioning by expressions of type ARRAY is unsupported",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a, [1] AS b \
             UNION DISTINCT SELECT true AS a, [2] AS b",
            "Type ARRAY is not supported in UNION DISTINCT operation",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS y \
             FROM (SELECT COLLATE('a','binary') AS c)",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, [STRUCT(1 AS b)] AS c \
             FROM UNNEST([1, 2]) x UNION DISTINCT SELECT [1], [STRUCT(2 AS b)]",
            "Type ARRAY is not supported in UNION DISTINCT operation",
            "NULLS LAST not supported with ascending sort order in aggregate functions.",
        ),
    ]);
}

#[test]
fn array_is_distinct_refuses_element_types_in_two_families() {
    // the positioned resolver gate refuses an element type that cannot group, even where the
    // unpositioned post-resolver rule (spelling FLOAT64 as DOUBLE) also applies, and whichever
    // select item comes first; a function body defers the unpositioned rule, as a view body does
    assert_service_replies(&[
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BOOL>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRING>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BYTES>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<NUMERIC>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<BIGNUMERIC>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<DATE>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<DATETIME>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<TIME>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<TIMESTAMP>))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([1.0])",
            "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INTERVAL>))",
            "Type ARRAY<INTERVAL> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([INTERVAL 1 DAY])",
            "Type ARRAY<INTERVAL> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>))",
            "Type ARRAY<STRUCT<x INT64>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x FLOAT64>>))",
            "Type ARRAY<STRUCT<x DOUBLE>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<i INTERVAL>>))",
            "Type ARRAY<STRUCT<i INTERVAL>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<a ARRAY<INT64>>>))",
            "Type ARRAY<STRUCT<a ARRAY<INT64>>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<GEOGRAPHY> because \
             the array's element type does not support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<JSON>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<JSON> because \
             the array's element type does not support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<g GEOGRAPHY>>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<STRUCT<g GEOGRAPHY>> \
             because the array's element type does not support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<j JSON>>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<STRUCT<j JSON>> \
             because the array's element type does not support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<s STRUCT<g GEOGRAPHY>>>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type \
             ARRAY<STRUCT<s STRUCT<g GEOGRAPHY>>> because the array's element type does not \
             support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<a ARRAY<GEOGRAPHY>>>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type \
             ARRAY<STRUCT<a ARRAY<GEOGRAPHY>>> because the array's element type does not \
             support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>)), \
             ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<GEOGRAPHY> because \
             the array's element type does not support grouping at [1:65]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)), \
             ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<GEOGRAPHY> because \
             the array's element type does not support grouping at [1:8]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<RANGE<DATE>>))",
            "Array of element type RANGE is not supported by ARRAY_IS_DISTINCT",
        ),
        // BigQuery has no FLOAT32 type name, so the refused set needs no FLOAT32 arm
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT32>))",
            "Type not found: FLOAT32 at [1:45]",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<ARRAY<INT64>>))",
            "Arrays of arrays are not supported at [1:39]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
             (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
             (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>)))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
             (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INTERVAL>)))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_aid_tf() AS SELECT \
             ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
             (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)))",
            "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<GEOGRAPHY> because \
             the array's element type does not support grouping at [1:43]",
        ),
    ]);
}
