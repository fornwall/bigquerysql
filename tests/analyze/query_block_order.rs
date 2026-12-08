//! The order BigQuery answers unpositioned query rules in when a statement breaks several.
//!
//! Dry runs against bigquerytest-503519 on 2026-12-06 measured every reply below.

use super::{ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_service_replies};

const SAFE_MD5: &str = "SAFE with function md5 is not supported.";
const SAFE_SUM: &str = "SAFE is unsupported with aggregate function sum";
const UNION: &str = "Type ARRAY is not supported in UNION DISTINCT operation";
const INTERSECT: &str =
    "Type ARRAY is not supported in INTERSECT DISTINCT or EXCEPT DISTINCT operation";
const PARTITION: &str = "Partitioning by expressions of type ARRAY is unsupported";
const BINARY: &str = "Collation 'binary' in collate function is not supported.";
const GROUPING_SETS: &str = "At most 4096 grouping sets are allowed, but 8192 were provided";
const BIT_AND_DISTINCT: &str = "Analytic function bit_and does not support DISTINCT.";
const ARRAY_AGG_NULLS: &str =
    "Analytic function array_agg does not support IGNORE NULLS or RESPECT NULLS.";
const ANALYTIC_WHERE: &str = "WHERE clause is not supported inside Window function call";
const RANGE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in RANGE clauses of analytic functions.";
const SUM_SHAPE: &str = "Function sum has both having expression and group by list. This is \
    not supported in multi-level aggregation.";
const MULTI_LEVEL: &str =
    "Multi-level aggregation not supported in ARRAY_AGG without IGNORE NULLS behavior";
const ELEMENTWISE: &str = "elementwise_sum aggregate function is not supported.";
const IS_FIRST: &str = "The argument to the function is_first() cannot be null or negative";
const NEAREST: &str =
    "Argument 3 to analytic function 'st_nearest_neighbors' has to be a constant.";
const THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with \
    privacy policy or specify threshold and privacy_unit_column options.";

#[test]
fn an_inner_query_blocks_violation_answers_before_its_readers() {
    assert_service_replies(&[
        (
            "SELECT 1 AS o FROM (SELECT SAFE.MD5('a') AS a), (SELECT SAFE.SUM(y) AS b FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            SAFE_MD5,
        ),
        (
            "SELECT 1 AS o FROM (SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT [1] AS x, \
             1 AS y, 'a' AS s)), (SELECT SAFE.MD5('a') AS b)",
            BIT_AND_DISTINCT,
        ),
        (
            "WITH w AS (SELECT SAFE.MD5('a') AS b) SELECT SAFE.SUM(y) AS a FROM (SELECT [1] AS \
             x, 1 AS y, 'a' AS s), w",
            SAFE_MD5,
        ),
        (
            "WITH w AS (SELECT SAFE.MD5('a') AS b) SELECT [1] AS x FROM w UNION DISTINCT SELECT \
             [2]",
            SAFE_MD5,
        ),
        (
            "SELECT [1] AS x FROM (SELECT SAFE.SUM(y) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s)) UNION DISTINCT SELECT [2]",
            SAFE_SUM,
        ),
        (
            "SELECT 1 AS a FROM (SELECT SAFE.MD5('a') AS a) TABLESAMPLE SYSTEM (1 PERCENT)",
            SAFE_MD5,
        ),
        (
            "SELECT [1] AS x FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) AS t1 JOIN (SELECT [1] AS \
             x, 1 AS y, 'a' AS s) AS t2 ON SAFE.MD5('a') IS NOT NULL UNION DISTINCT SELECT [2]",
            SAFE_MD5,
        ),
        // the aggregation is the projection's input, its expression subquery included
        (
            "SELECT SAFE.SUM(y) AS a, (SELECT SAFE.MD5('a') FROM (SELECT [1] AS x UNION \
             DISTINCT SELECT [2])) AS b FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            SAFE_SUM,
        ),
    ]);
}

#[test]
fn a_query_block_answers_its_clauses_in_the_order_it_computes_them() {
    assert_service_replies(&[
        (
            "SELECT SAFE.SUM(y) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) WHERE \
             SAFE.MD5('a') IS NOT NULL",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.SUM(t1.y) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) AS t1 JOIN \
             (SELECT [1] AS x, 1 AS y, 'a' AS s) AS t2 ON SAFE.MD5('a') IS NOT NULL",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.SUM(y) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) GROUP BY \
             SAFE.MD5('a')",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.SUM(y) AS a, SAFE.MD5('a') AS k FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s) GROUP BY k",
            SAFE_MD5,
        ),
        (
            "SELECT COUNT(*) OVER (PARTITION BY x) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) \
             ORDER BY SAFE.MD5('a')",
            PARTITION,
        ),
        (
            "SELECT COUNT(*) OVER (PARTITION BY x) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) \
             WHERE true QUALIFY SAFE.MD5('a') IS NOT NULL",
            PARTITION,
        ),
        // a select list's other expressions are the input of its window functions
        (
            "SELECT SUM(y WHERE y > 0) OVER () AS a, COLLATE('a','binary') AS b FROM (SELECT [1] \
             AS x, 1 AS y, 'a' AS s)",
            BINARY,
        ),
        (
            "SELECT SAFE.MD5(CAST(BIT_AND(DISTINCT y) OVER () AS STRING)) AS a FROM (SELECT [1] \
             AS x, 1 AS y, 'a' AS s)",
            BIT_AND_DISTINCT,
        ),
        (
            "FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) |> SELECT SAFE.MD5('a') AS b, y |> \
             AGGREGATE SAFE.SUM(y) AS a",
            SAFE_MD5,
        ),
    ]);
}

#[test]
fn a_set_operation_checks_its_column_types_after_reading_its_inputs() {
    // UNION DISTINCT after its last input, INTERSECT and EXCEPT DISTINCT after their first
    assert_service_replies(&[
        (
            "SELECT b'z' AS b, [2] AS x UNION DISTINCT SELECT SAFE.MD5('a'), [1]",
            SAFE_MD5,
        ),
        (
            "SELECT [1] AS x UNION DISTINCT SELECT [2] UNION DISTINCT SELECT [3] FROM (SELECT \
             SAFE.MD5('a') AS m)",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.MD5('a') AS m, [1] AS x INTERSECT DISTINCT SELECT b'z', [2]",
            SAFE_MD5,
        ),
        (
            "SELECT [1] AS x FROM (SELECT SAFE.MD5('a') AS m) EXCEPT DISTINCT SELECT [2]",
            SAFE_MD5,
        ),
        (
            "SELECT [1] AS x INTERSECT DISTINCT SELECT [2] FROM (SELECT SAFE.MD5('a') AS m)",
            INTERSECT,
        ),
        (
            "SELECT [1] AS x EXCEPT DISTINCT SELECT [2] FROM (SELECT SAFE.MD5('a') AS m)",
            INTERSECT,
        ),
        (
            "SELECT [1] AS x INTERSECT DISTINCT SELECT [2] FROM (SELECT [3] AS x UNION DISTINCT \
             SELECT [4])",
            INTERSECT,
        ),
        (
            "(SELECT [1] AS x UNION DISTINCT SELECT [2]) INTERSECT DISTINCT SELECT [3]",
            UNION,
        ),
        (
            "SELECT [1] AS x UNION DISTINCT (SELECT [2] INTERSECT DISTINCT SELECT [3])",
            INTERSECT,
        ),
        (
            "SELECT SAFE.MD5('a') AS m FROM (SELECT [1] AS x INTERSECT DISTINCT SELECT [2] FROM \
             (SELECT SAFE.ASCII(b'a') AS z))",
            INTERSECT,
        ),
    ]);
}

#[test]
fn a_call_answers_safe_and_collation_before_its_arguments_and_the_rest_after() {
    assert_service_replies(&[
        (
            "SELECT ARRAY_INCLUDES([SAFE.MD5('a')], b'a') AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT ARRAY_INCLUDES([COLLATE('a','binary')], 'a') AS a FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            BINARY,
        ),
        (
            "SELECT COUNT(DISTINCT [SAFE.MD5('a')]) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s)",
            SAFE_MD5,
        ),
        (
            "SELECT APPROX_COUNT_DISTINCT([SAFE.MD5('a')]) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT COUNT(DISTINCT [SAFE.MD5('a')]) OVER () AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT ARRAY_AGG(SAFE.MD5('a') HAVING MAX y) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.SUM(y) OVER (PARTITION BY SAFE.MD5('a')) AS a FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT COLLATE(CAST(SAFE.MD5('a') AS STRING), 'binary') AS a FROM (SELECT [1] AS x, \
             1 AS y, 'a' AS s)",
            BINARY,
        ),
        (
            "SELECT (COLLATE(CAST(SAFE.MD5('a') AS STRING),'und:ci') IS DISTINCT FROM 'b') AS a \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            "Function '$is_distinct_from' with collation 'und:ci' is not supported.",
        ),
        (
            "SELECT RANGE_BUCKET(COLLATE(CAST(SAFE.MD5('a') AS STRING),'und:ci'), ['b']) AS a \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            "Function 'range_bucket' with collation 'und:ci' is not supported.",
        ),
        (
            "SELECT ([COLLATE('a','binary')] IS DISTINCT FROM ['b']) AS a FROM (SELECT [1] AS x, \
             1 AS y, 'a' AS s)",
            "Function '$is_distinct_from' with collation '[binary]' is not supported.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([COLLATE('a','und:ci')]) AS a, SAFE.MD5('a') AS b FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            "Collation is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT APPROX_COUNT_DISTINCT(COLLATE(s,'und:ci')) AS a, COUNT(DISTINCT x) AS b FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            "Function 'approx_count_distinct' with collation 'und:ci' is not supported.",
        ),
    ]);
    // a call's WHERE filter is read after the call's own checks
    assert_service_replies(&[
        (
            "SELECT ARRAY_AGG(COLLATE('a','binary') WHERE y > 0) AS a FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            BINARY,
        ),
        (
            "SELECT ARRAY_AGG(y WHERE COLLATE('a','binary') IS NOT NULL) AS a FROM (SELECT [1] AS \
             x, 1 AS y, 'a' AS s)",
            "WHERE clause not supported in ARRAY_AGG without IGNORE NULLS behavior",
        ),
        (
            "SELECT SUM(y WHERE SAFE.MD5('a') IS NOT NULL) OVER () AS a FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            ANALYTIC_WHERE,
        ),
    ]);
}

#[test]
fn a_window_answers_its_partitioning_before_its_functions_and_each_function_in_turn() {
    assert_service_replies(&[
        (
            "SELECT SAFE.SUM(y) OVER (PARTITION BY x) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s)",
            PARTITION,
        ),
        (
            "SELECT COUNT(DISTINCT x) OVER (PARTITION BY x) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s)",
            PARTITION,
        ),
        (
            "SELECT TF_IDF([s]) OVER (PARTITION BY x) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s)",
            PARTITION,
        ),
        (
            "SELECT COUNT(*) OVER w AS b, SAFE.SUM(y) OVER w AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s) WINDOW w AS (PARTITION BY x)",
            PARTITION,
        ),
        (
            "SELECT SUM(y) OVER w AS a, SAFE.AVG(y) OVER w AS b FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s) WINDOW w AS (ORDER BY y ASC NULLS LAST RANGE UNBOUNDED PRECEDING)",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(y WHERE y > 0) OVER (w ROWS UNBOUNDED PRECEDING) AS b, SUM(y) OVER (w \
             RANGE UNBOUNDED PRECEDING) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) WINDOW w \
             AS (ORDER BY y ASC NULLS LAST)",
            ANALYTIC_WHERE,
        ),
        (
            "SELECT SUM(y) OVER (w RANGE UNBOUNDED PRECEDING) AS a, SUM(y WHERE y > 0) OVER (w \
             ROWS UNBOUNDED PRECEDING) AS b FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) WINDOW w \
             AS (ORDER BY y ASC NULLS LAST)",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT BIT_AND(DISTINCT y) OVER () AS b, SUM(y WHERE y > 0) OVER () AS a FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            BIT_AND_DISTINCT,
        ),
        (
            "SELECT SUM(y WHERE y > 0) OVER () AS a, BIT_AND(DISTINCT y) OVER () AS b FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            ANALYTIC_WHERE,
        ),
        // measured 2026-12-08
        (
            "SELECT ARRAY_AGG(DISTINCT y) OVER () AS a, ARRAY_AGG(y IGNORE NULLS) OVER () AS b \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            "Analytic function array_agg does not support DISTINCT.",
        ),
        (
            "SELECT ARRAY_AGG(y IGNORE NULLS) OVER () AS a, ARRAY_AGG(DISTINCT y) OVER () AS b \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            ARRAY_AGG_NULLS,
        ),
        (
            "SELECT COUNT(*) OVER (PARTITION BY x) AS c, ARRAY_AGG(y IGNORE NULLS) OVER () AS a \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            PARTITION,
        ),
        (
            "SELECT ARRAY_AGG(y IGNORE NULLS) OVER () AS a, COUNT(*) OVER (PARTITION BY x) AS c \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            ARRAY_AGG_NULLS,
        ),
        (
            "SELECT ARRAY_AGG(y IGNORE NULLS) OVER () AS a, SAFE.MD5('a') AS b FROM (SELECT [1] \
             AS x, 1 AS y, 'a' AS s)",
            SAFE_MD5,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY y) AS f, ARRAY_AGG(y IGNORE NULLS) OVER () AS a \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            ARRAY_AGG_NULLS,
        ),
        (
            "SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS m, ANY_VALUE(f) AS g FROM (SELECT \
             ARRAY_AGG(y IGNORE NULLS) OVER () AS f, y FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            ARRAY_AGG_NULLS,
        ),
        (
            "SELECT ARRAY_AGG(y IGNORE NULLS) OVER () AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s UNION DISTINCT SELECT [2], 2, 'b')",
            UNION,
        ),
    ]);
}

#[test]
fn a_multi_level_aggregates_shape_answers_after_the_aggregates_of_its_scan() {
    assert_service_replies(&[
        (
            "SELECT SUM(SUM(y) GROUP BY y HAVING SUM(y) > 0) AS a, SUM(SUM(y) GROUP BY y HAVING \
             SAFE.SUM(y) > 0) AS b FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            SUM_SHAPE,
        ),
        (
            "SELECT MAX(y GROUP BY y) AS a, SAFE.AVG(y) AS b FROM (SELECT [1] AS x, 1 AS y, 'a' \
             AS s)",
            "SAFE is unsupported with aggregate function avg",
        ),
        (
            "SELECT MAX(y GROUP BY y) AS a, COLLATE('a','binary') AS b FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            "Function max has empty aggregate function list. This is not supported in \
             multi-level aggregation.",
        ),
        (
            "SELECT SUM(SUM(y) GROUP BY y HAVING SUM(y) > 0) AS b, MAX(y GROUP BY y) AS a FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s)",
            SUM_SHAPE,
        ),
        (
            "SELECT SUM(SUM(y) GROUP BY y HAVING SUM(y) > 0) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s) HAVING SAFE.MD5('a') IS NOT NULL",
            SUM_SHAPE,
        ),
        (
            "SELECT SUM(SUM(y) GROUP BY y HAVING SUM(y) > 0) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s) GROUP BY SAFE.MD5('a')",
            SAFE_MD5,
        ),
    ]);
}

#[test]
fn rewrite_is_first_and_aggregate_only_refusals_answer_after_every_query_block() {
    // in that order: multi-level rewrites, the IS_FIRST count, the ST_NEAREST_NEIGHBORS
    // arguments, aggregate-only functions
    assert_service_replies(&[
        (
            "SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS a FROM (SELECT ELEMENTWISE_SUM(x) AS b, 1 AS \
             y FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            MULTI_LEVEL,
        ),
        (
            "SELECT ELEMENTWISE_SUM(x) AS b FROM (SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS a, [1] \
             AS x FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            MULTI_LEVEL,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY y) AS b, ARRAY_AGG(SUM(y) GROUP BY y) AS m FROM \
             (SELECT [1] AS x, 1 AS y, 'a' AS s) GROUP BY y",
            MULTI_LEVEL,
        ),
        (
            "SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS m, ANY_VALUE(f) AS g FROM (SELECT \
             IS_FIRST(-1) OVER (ORDER BY y) AS f, y FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            MULTI_LEVEL,
        ),
        (
            "SELECT ELEMENTWISE_AVG(x) AS a, COLLATE('a','binary') AS b FROM (SELECT [1] AS x, 1 \
             AS y, 'a' AS s)",
            BINARY,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY y) AS b, ELEMENTWISE_SUM(x) AS e FROM (SELECT [1] \
             AS x, 1 AS y, 'a' AS s) GROUP BY y",
            IS_FIRST,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY y) AS b FROM (SELECT ELEMENTWISE_SUM(x) AS e, 1 \
             AS y FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)) WHERE e IS NOT NULL",
            IS_FIRST,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY y) AS b FROM (SELECT \
             ST_NEAREST_NEIGHBORS(y, ST_GEOGPOINT(0,0), ST_GEOGPOINT(y,1), 2) OVER () AS a, y \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s)) WHERE a IS NOT NULL",
            IS_FIRST,
        ),
        (
            "SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS m, ANY_VALUE(f) AS g FROM (SELECT \
             ST_NEAREST_NEIGHBORS(y, ST_GEOGPOINT(0,0), ST_GEOGPOINT(y,1), 2) OVER () AS f, y \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            MULTI_LEVEL,
        ),
        (
            "SELECT ARRAY_AGG(SUM(y) GROUP BY y) AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) \
             GROUP BY CUBE(s,s,s,s,s,s,s,s,s,s,s,s,s)",
            GROUPING_SETS,
        ),
    ]);
    // BigQuery names the argument's kind, and skips both rules, as it does the IS_FIRST count,
    // on a column nobody reads; this analyzer reads such a column only for IS_FIRST, and
    // refuses when it cannot tell whether a column under an aggregation is read
    assert_diverging_replies(&[
        (
            "SELECT ST_NEAREST_NEIGHBORS(y, ST_GEOGPOINT(0,0), ST_GEOGPOINT(y,1), 2) OVER () AS \
             a, ELEMENTWISE_SUM(x) AS e FROM (SELECT [1] AS x, 1 AS y, 'a' AS s) GROUP BY y",
            NEAREST,
            "Argument 3 to analytic function 'st_nearest_neighbors' has to be a constant. Found \
             Function.",
        ),
        (
            "SELECT 1 AS o FROM (SELECT ST_NEAREST_NEIGHBORS(y, ST_GEOGPOINT(0,0), \
             ST_GEOGPOINT(y,1), 2) OVER () AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            NEAREST,
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT 1 AS o FROM (SELECT ELEMENTWISE_SUM(x) AS a FROM (SELECT [1] AS x, 1 AS y, \
             'a' AS s))",
            ELEMENTWISE,
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ELEMENTWISE_SUM(x) AS a FROM (SELECT IS_FIRST(-1) OVER (ORDER BY y) AS f, x \
             FROM (SELECT [1] AS x, 1 AS y, 'a' AS s))",
            "unsupported: the NULL or negative IS_FIRST count check of an unevaluated argument, \
             or of a call in a WITH query or computed column the statement may never read",
            ELEMENTWISE,
        ),
    ]);
}

#[test]
fn privacy_grouping_sets_and_view_options_answer_before_the_query_rules() {
    assert_service_replies(&[
        (
            "SELECT [1] AS x FROM (SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT \
             1 AS uid)) UNION DISTINCT SELECT [2]",
            THRESHOLD,
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT 1 AS uid FROM (SELECT \
             1 AS w) TABLESAMPLE SYSTEM (10 PERCENT))",
            THRESHOLD,
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1, delta=1e-5) COUNT(*) AS a FROM \
             (SELECT 1 AS uid, [1] AS x UNION DISTINCT SELECT 2, [2])",
            "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy \
             unit column at [1:1]",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1, delta=1e-5, \
             privacy_unit_column=uid) ARRAY_AGG(y) AS a FROM (SELECT 1 AS uid, 1 AS y FROM \
             (SELECT 1 AS w) TABLESAMPLE SYSTEM (10 PERCENT))",
            "Unsupported function in DIFFERENTIAL_PRIVACY clause: ARRAY_AGG at [1:90]",
        ),
        (
            "SELECT [1] AS x FROM (SELECT 1 AS y, 1 AS z) PIVOT(ARRAY_AGG(y) AS a FOR z IN (1)) \
             UNION DISTINCT SELECT [2]",
            "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported unless \
             IGNORE NULLS is specified at [1:52]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS y, 1 AS z) PIVOT(ARRAY_AGG(y) AS a FOR z IN (1)) \
             TABLESAMPLE SYSTEM (10 PERCENT)",
            "Use of aggregate function ARRAY_AGG as PIVOT expression is not supported unless \
             IGNORE NULLS is specified at [1:45]",
        ),
        (
            "SELECT SAFE.MD5('a') AS a FROM (SELECT 1 AS a FROM (SELECT [1] AS x, 1 AS y, 'a' AS \
             s) GROUP BY CUBE(y,y,y,y,y,y,y,y,y,y,y,y,y))",
            GROUPING_SETS,
        ),
        (
            "SELECT 1 AS a FROM (SELECT 1 AS w) TABLESAMPLE SYSTEM (10 PERCENT) UNION ALL SELECT \
             1 FROM (SELECT 1 AS y) GROUP BY CUBE(y,y,y,y,y,y,y,y,y,y,y,y,y)",
            GROUPING_SETS,
        ),
        // a view body's grouping sets are checked when the view is created
        (
            "CREATE VIEW sq_scratch.zz_order_v AS SELECT 1 AS a FROM (SELECT 1 AS y) GROUP BY \
             CUBE(y,y,y,y,y,y,y,y,y,y,y,y,y)",
            GROUPING_SETS,
        ),
        (
            "CREATE VIEW sq_scratch.zz_order_v OPTIONS(description='a', description='b') AS \
             SELECT 1 AS a FROM (SELECT 1 AS y) GROUP BY CUBE(y,y,y,y,y,y,y,y,y,y,y,y,y)",
            GROUPING_SETS,
        ),
        (
            "CREATE VIEW sq_scratch.zz_order_v OPTIONS(description='a', description='b') AS \
             SELECT SAFE.MD5('a') AS c",
            "'description' is specified more than once in table OPTIONS",
        ),
    ]);
}
