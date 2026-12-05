use super::{ACCEPTED_OUTRIGHT, assert_product_restrictions, assert_service_replies, resolved};

#[track_caller]
fn assert_safe_error_mode(sqls: &[&str]) {
    for sql in sqls {
        let tree = resolved(sql);
        assert!(tree.contains("{SAFE_ERROR_MODE}"), "for `{sql}`:\n{tree}");
    }
}

#[test]
fn a_safe_analytic_call_is_refused() {
    assert_service_replies(&[
        (
            "SELECT SAFE.SUM(x) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT SAFE.COUNT(*) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function $count_star",
        ),
        (
            "SELECT SAFE.ROW_NUMBER() OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function row_number",
        ),
        (
            "SELECT SAFE.LAG(x) OVER (ORDER BY x) FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function lag",
        ),
        (
            "SELECT SAFE.PERCENTILE_CONT(x, 0.5) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function percentile_cont",
        ),
        (
            "SELECT SAFE.RANK() OVER (ORDER BY x) FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function rank",
        ),
        (
            "SELECT SAFE.FIRST_VALUE(x) OVER (ORDER BY x) FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function first_value",
        ),
        (
            "SELECT SAFE.ARRAY_AGG(x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function array_agg",
        ),
        (
            "SELECT SAFE.ANY_VALUE(x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function any_value",
        ),
        (
            "SELECT SAFE.CORR(x, x) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function corr",
        ),
        (
            "SELECT SAFE.NTILE(2) OVER (ORDER BY x) FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function ntile",
        ),
        (
            "SELECT SAFE.COUNT(x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function count",
        ),
        (
            "SELECT SAFE.SUM(DISTINCT x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT SAFE.SUM(x) OVER (w) FROM UNNEST([1]) x WINDOW w AS ()",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT SAFE.SUM(x) OVER () FROM UNNEST([1]) x QUALIFY SAFE.SUM(x) OVER () > 0",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT `SAFE`.SUM(x) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT safe.sum(x) OVER () FROM UNNEST([1.0]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT SAFE.ARRAY_AGG(DISTINCT x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function array_agg",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x) OVER () FROM UNNEST([1]) x",
            "Analytic function array_agg does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.vv1 AS SELECT SAFE.SUM(x) OVER () AS a FROM UNNEST([1.0]) x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn earlier_rules_answer_before_the_safe_analytic_rule() {
    assert_service_replies(&[
        (
            "SELECT SAFE.LENGTH('a') OVER () FROM UNNEST([1]) x",
            "Function LENGTH does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT SAFE.SUBSTR('abc', 1) OVER () FROM UNNEST([1]) x",
            "Function SUBSTR does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT GROUPING(x) OVER () FROM UNNEST([1]) x GROUP BY x",
            "Aggregate function GROUPING does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT SAFE.SUM(nosuchcol) OVER () FROM UNNEST([1]) x",
            "Unrecognized name: nosuchcol at [1:17]",
        ),
        (
            "SELECT SAFE.SUM(x) OVER (ORDER BY nosuchcol) FROM UNNEST([1]) x",
            "Unrecognized name: nosuchcol at [1:35]",
        ),
        (
            "SELECT SAFE.SUM(x) OVER (PARTITION BY nosuchcol) FROM UNNEST([1]) x",
            "Unrecognized name: nosuchcol at [1:39]",
        ),
        (
            "SELECT SAFE.LAG(x) OVER () FROM UNNEST([1]) x",
            "Window ORDER BY is required for analytic function lag at [1:25]",
        ),
        (
            "SELECT SAFE.SUM(x IGNORE NULLS) OVER () FROM UNNEST([1]) x",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function SUM at [1:8]",
        ),
        (
            "SELECT SAFE.LAG(x IGNORE NULLS) OVER (ORDER BY x) FROM UNNEST([1]) x",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function LAG at [1:8]",
        ),
        (
            "SELECT SAFE.SUM(x) OVER (RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) x",
            "A RANGE-based window including an OFFSET PRECEDING or OFFSET FOLLOWING window \
             frame boundary requires an ORDER BY at [1:26]",
        ),
        (
            "SELECT SAFE.ROW_NUMBER(1) OVER () FROM UNNEST([1]) x",
            "No matching signature for analytic function ROW_NUMBER\n  \
             Argument types: INT64\n  \
             Signature: ROW_NUMBER()\n    \
             Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        // Of two SAFE calls, the inner one is named, in either nesting.
        (
            "SELECT SAFE.SUM(x) OVER () FROM (SELECT SAFE.MAX(y) AS x FROM UNNEST([1]) y)",
            "SAFE is unsupported with aggregate function max",
        ),
        (
            "SELECT SAFE.MAX(x) FROM (SELECT SAFE.SUM(y) OVER () AS x FROM UNNEST([1]) y)",
            "SAFE is unsupported with analytic function sum",
        ),
    ]);
}

#[test]
fn the_safe_error_mode_gate_answers_before_the_over_clause_one() {
    // A reserved name comes back backquoted and every other name bare.
    assert_service_replies(&[
        (
            "SELECT SAFE.GROUPING(x) OVER () FROM UNNEST([1.0]) x GROUP BY x",
            "Function `GROUPING` does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.GROUPING(x) FROM UNNEST([1]) x GROUP BY x",
            "Function `GROUPING` does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.GROUPING(1) FROM UNNEST([1]) x GROUP BY x",
            "Function `GROUPING` does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.ARRAY_INCLUDES([1], 1)",
            "Function ARRAY_INCLUDES does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.ARRAY_INCLUDES_ALL([1], [1])",
            "Function ARRAY_INCLUDES_ALL does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.ARRAY_INCLUDES_ANY([1], [1])",
            "Function ARRAY_INCLUDES_ANY does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.FIRST(u) FROM UNNEST([1, 2]) AS u",
            "Function FIRST does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT SAFE.LAST(u) FROM UNNEST([1, 2]) AS u",
            "Function LAST does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE (ORDER BY x MEASURES \
             SAFE.MATCH_NUMBER() AS m PATTERN (a) DEFINE a AS TRUE)",
            "Function MATCH_NUMBER does not support SAFE error mode at [1:68]",
        ),
    ]);
}

#[test]
fn the_unpositioned_safe_refusal_lower_cases_the_name_unquoted() {
    // Unlike the positioned sentence, this one leaves even a reserved keyword unquoted.
    assert_service_replies(&[
        (
            "SELECT SAFE.IF(TRUE, 1, 2)",
            "SAFE with function if is not supported.",
        ),
        (
            "SELECT SAFE.CURRENT_DATE()",
            "SAFE with function current_date is not supported.",
        ),
        (
            "SELECT SAFE.CURRENT_TIMESTAMP()",
            "SAFE with function current_timestamp is not supported.",
        ),
        (
            "SELECT SAFE.LENGTH('abc')",
            "SAFE with function length is not supported.",
        ),
        (
            "SELECT SAFE.ERROR('x')",
            "SAFE with function error is not supported.",
        ),
    ]);
}

#[test]
fn safe_ascii_is_refused_for_the_bytes_overload_alone() {
    #[rustfmt::skip]
    assert_service_replies(&[
        ("SELECT SAFE.ASCII(b'a')", "SAFE with function ascii is not supported."),
        (
            r"SELECT SAFE.ASCII(b'\xc3\xa9')",
            "SAFE with function ascii is not supported.",
        ),
        ("SELECT SAFE.ASCII('a')", ACCEPTED_OUTRIGHT),
        ("SELECT SAFE.ASCII(NULL)", ACCEPTED_OUTRIGHT),
        (
            "CREATE VIEW sq_scratch.zz_safe_ascii_v AS SELECT SAFE.ASCII(b'a') AS c",
            ACCEPTED_OUTRIGHT,
        ),
        ("CREATE FUNCTION sq_scratch.zz_safe_ascii_f() AS (SAFE.ASCII(b'a'))", ACCEPTED_OUTRIGHT),
        (
            "CREATE TABLE sq_scratch.zz_safe_ascii_t AS SELECT SAFE.ASCII(b'a') AS c",
            "SAFE with function ascii is not supported.",
        ),
    ]);
    // The refusal turns on the matched overload, so it is unpositioned.
    assert_product_restrictions(&[(
        "SELECT SAFE.ASCII(b'a')",
        "SAFE with function ascii is not supported.",
    )]);
    assert_safe_error_mode(&["SELECT SAFE.ASCII('a')"]);
}

#[test]
fn a_qualified_analytic_call_reaches_the_name_lookup() {
    assert_service_replies(&[
        (
            "SELECT SAFE.NOSUCHFN(x) OVER () FROM UNNEST([1]) x",
            "Function not found: NOSUCHFN at [1:8]",
        ),
        (
            "SELECT sq_scratch.nosuchfn(x) OVER () FROM UNNEST([1]) x",
            "Function not found: sq_scratch.nosuchfn at [1:8]",
        ),
        (
            "SELECT SAFE.SUMX(x) OVER () FROM UNNEST([1]) x",
            "Function not found: SUMX; Did you mean SAFE.sum? at [1:8]",
        ),
        (
            "SELECT SUMX(x) OVER () FROM UNNEST([1]) x",
            "Function not found: SUMX; Did you mean sum? at [1:8]",
        ),
        (
            "SELECT NET.HOST(s) OVER () FROM UNNEST(['a']) s",
            "Function NET.HOST does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT SAFE.NET.HOST(s) OVER () FROM UNNEST(['a']) s",
            "Function NET.HOST does not support an OVER clause at [1:8]",
        ),
    ]);
}

#[test]
fn a_two_part_builtin_aggregate_takes_an_over_clause() {
    #[rustfmt::skip]
    assert_service_replies(&[
        ("SELECT HLL_COUNT.INIT(x) OVER () FROM UNNEST([1]) x", ACCEPTED_OUTRIGHT),
        ("SELECT HLL_COUNT.MERGE(b) OVER () FROM UNNEST([b'a']) b", ACCEPTED_OUTRIGHT),
        ("SELECT HLL_COUNT.MERGE_PARTIAL(b) OVER () FROM UNNEST([b'a']) b", ACCEPTED_OUTRIGHT),
        ("SELECT `hll_count.init`(x) OVER () FROM UNNEST([1]) x", ACCEPTED_OUTRIGHT),
        (
            "SELECT HLL_COUNT.EXTRACT(b) OVER () FROM UNNEST([b'a']) b",
            "Function HLL_COUNT.EXTRACT does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT SAFE.HLL_COUNT.INIT(x) OVER () FROM UNNEST([1]) x",
            "SAFE is unsupported with analytic function init",
        ),
        (
            "SELECT HLL_COUNT.INIT(DISTINCT x) OVER () FROM UNNEST([1]) x",
            "Analytic function init does not support DISTINCT.",
        ),
        (
            "SELECT HLL_COUNT.INIT(x IGNORE NULLS) OVER () FROM UNNEST([1]) x",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             HLL_COUNT.INIT at [1:8]",
        ),
    ]);
}

#[test]
fn a_created_view_exempts_aggregate_call_restrictions() {
    assert_service_replies(&[
        (
            "SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type STRUCT",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(DISTINCT [y]) AS c FROM (SELECT 1 AS y)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COUNT(DISTINCT [y]) AS c \
             FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type STRUCT",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(DISTINCT [y]) OVER () AS c FROM (SELECT 1 AS y)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type ARRAY",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COUNT(DISTINCT [y]) OVER () AS c \
             FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT SUM(x HAVING MAX y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function sum.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT SUM(x HAVING MAX y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MIN y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT ARRAY_AGG(x HAVING MIN y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT SAFE.COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "SAFE is unsupported with aggregate function count",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE OR REPLACE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT SAFE.COUNT(*) AS c FROM (SELECT 1 AS y)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT COUNT(DISTINCT s) AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type STRUCT",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT COUNT(DISTINCT s) OVER () AS c FROM (SELECT STRUCT(1 AS a) AS s)",
            "Analytic aggregate functions with DISTINCT cannot be used with arguments of \
             type STRUCT",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS SELECT ARRAY_AGG(x HAVING MIN y) AS c \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
    ]);
}

#[test]
fn a_created_view_exempts_analytic_distinct_refusals() {
    #[rustfmt::skip]
    assert_service_replies(&[
        (
            "SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function array_agg does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE VIEW IF NOT EXISTS sq_scratch.zz_x22_v AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT STRING_AGG(DISTINCT s) OVER () AS a FROM (SELECT 'x' AS s)",
            "Analytic function string_agg does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT STRING_AGG(DISTINCT s) OVER () AS a FROM (SELECT 'x' AS s)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT LOGICAL_AND(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            "Analytic function logical_and does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT LOGICAL_AND(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNTIF(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            "Analytic function countif does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNTIF(DISTINCT b) OVER () AS a FROM (SELECT true AS b)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT APPROX_COUNT_DISTINCT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_count_distinct does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_COUNT_DISTINCT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT APPROX_QUANTILES(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_quantiles does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_QUANTILES(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT APPROX_TOP_COUNT(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_top_count does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_TOP_COUNT(DISTINCT y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT APPROX_TOP_SUM(DISTINCT y, y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function approx_top_sum does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT APPROX_TOP_SUM(DISTINCT y, y, 2) OVER () AS a FROM (SELECT 1 AS y)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
             SELECT BIT_AND(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        ("SELECT COUNT(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)", ACCEPTED_OUTRIGHT),
        ("SELECT MIN(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)", ACCEPTED_OUTRIGHT),
        (
            "SELECT ANY_VALUE(x HAVING MAX y) AS c FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT HLL_COUNT.MERGE(DISTINCT b) OVER () AS a \
             FROM (SELECT CAST(NULL AS BYTES) AS b)",
            "Analytic function merge does not support DISTINCT.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT HLL_COUNT.MERGE(DISTINCT b) OVER () AS a \
             FROM (SELECT CAST(NULL AS BYTES) AS b)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT SAFE.HLL_COUNT.INIT(x) OVER () AS a FROM (SELECT 1 AS x)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_created_view_keeps_threshold_and_positioned_gates() {
    assert_service_replies(&[
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy \
             policy or specify threshold and privacy_unit_column options.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_groups_contributed=2, threshold=1, privacy_unit_column=uid) \
             COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: max_groups_contributed",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(max_rows_contributed=2, threshold=1, privacy_unit_column=uid) \
             COUNT(*) AS c FROM (SELECT 1 AS uid)",
            "Unsupported option for SELECT WITH AGGREGATION_THRESHOLD: max_rows_contributed",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT COUNT(DISTINCT CAST(NULL AS JSON)) AS c FROM (SELECT 1 AS y)",
            "Aggregate functions with DISTINCT cannot be used with arguments of type JSON \
             at [1:43]",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
             SELECT PERCENTILE_CONT(DISTINCT y, 0.5) OVER () AS a FROM (SELECT 1 AS y)",
            "DISTINCT is not allowed for analytic function percentile_cont at [1:43]",
        ),
    ]);
}

#[test]
fn a_temporary_view_is_refused_before_its_options_and_body_rules() {
    const UNSUPPORTED: &str = "CREATE TEMP VIEW is unsupported";
    assert_product_restrictions(&[
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS c",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMPORARY VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS c",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT SAFE.SUM(y) AS c FROM (SELECT 1 AS y)",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS \
             SELECT ARRAY_AGG(DISTINCT y) OVER () AS a FROM (SELECT 1 AS y)",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv OPTIONS(use_longest_match = true) \
             AS SELECT 1 AS x",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT COLLATE('a','binary') AS x",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS `bad!name`",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP VIEW sq_scratch.zz_x22_tv \
             OPTIONS(description = 'x', description = 'y') AS SELECT 1 AS a",
            UNSUPPORTED,
        ),
        (
            "CREATE TEMP RECURSIVE VIEW sq_scratch.zz_x22_tv AS SELECT 1 AS x",
            "CREATE RECURSIVE VIEW is not supported.",
        ),
    ]);
}

#[test]
fn safe_is_refused_on_builtins_the_upstream_flag_allows() {
    assert_product_restrictions(&[
        (
            "SELECT SAFE.LENGTH(label) FROM t",
            "SAFE with function length is not supported.",
        ),
        (
            "SELECT SAFE.LeNgTh(label) FROM t",
            "SAFE with function length is not supported.",
        ),
        (
            "SELECT SAFE.OCTET_LENGTH(label) FROM t",
            "SAFE with function octet_length is not supported.",
        ),
        (
            "SELECT SAFE.CHARACTER_LENGTH(label) FROM t",
            "SAFE with function character_length is not supported.",
        ),
        (
            "SELECT SAFE.COALESCE(x, 2) FROM t",
            "SAFE with function coalesce is not supported.",
        ),
        (
            "SELECT SAFE.UPPER(label) FROM t",
            "SAFE with function upper is not supported.",
        ),
        (
            "SELECT SAFE.SAFE_ADD(x, 1) FROM t",
            "SAFE with function safe_add is not supported.",
        ),
        (
            "SELECT SAFE.EDIT_DISTANCE('a', 'b')",
            "SAFE with function edit_distance is not supported.",
        ),
        (
            "SELECT SAFE.SUM(x) FROM t",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT SAFE.MIN(x) FROM t",
            "SAFE is unsupported with aggregate function min",
        ),
        (
            "SELECT SAFE.COUNTIF(x > 0) FROM t",
            "SAFE is unsupported with aggregate function countif",
        ),
        (
            "SELECT SAFE.COUNT(*) FROM t",
            "SAFE is unsupported with aggregate function $count_star",
        ),
    ]);
    assert_safe_error_mode(&[
        "SELECT SAFE.ABS(x) FROM t",
        "SELECT SAFE.SUBSTR(label, 1) FROM t",
        "SELECT SAFE.SUBSTRING(label, 1) FROM t",
        "SELECT SAFE.CEILING(x) FROM t",
        "SELECT SAFE.CEIL(x) FROM t",
        "SELECT SAFE.POWER(x, 2) FROM t",
        "SELECT SAFE.POW(x, 2) FROM t",
        "SELECT SAFE.DIV(x, 2) FROM t",
        "SELECT SAFE.CONCAT(label, 'a') FROM t",
        "SELECT SAFE.FROM_BASE64('YQ==')",
        "SELECT SAFE.FROM_BASE32('MFRGG===')",
        "SELECT SAFE.PARSE_DATE('%Y-%m-%d', label) FROM t",
    ]);
}
