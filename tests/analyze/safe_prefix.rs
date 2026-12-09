use super::{ACCEPTED, assert_outcomes, assert_product_restrictions, resolved};

#[track_caller]
fn assert_safe_error_mode(sqls: &[&str]) {
    for sql in sqls {
        let tree = resolved(sql);
        assert!(tree.contains("{SAFE_ERROR_MODE}"), "for `{sql}`:\n{tree}");
    }
}

#[test]
fn a_safe_analytic_call_is_refused() {
    assert_outcomes(&[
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
            ACCEPTED,
        ),
    ]);
}

#[test]
fn earlier_errors_are_reported_before_a_safe_analytic_call() {
    assert_outcomes(&[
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
fn the_safe_error_mode_is_checked_before_the_over_clause() {
    // A reserved name comes back backquoted and every other name bare.
    assert_outcomes(&[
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
fn an_unpositioned_safe_refusal_names_the_function_in_lower_case() {
    // Unlike the positioned sentence, this one leaves even a reserved keyword unquoted.
    assert_outcomes(&[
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
    assert_outcomes(&[
        ("SELECT SAFE.ASCII(b'a')", "SAFE with function ascii is not supported."),
        (
            r"SELECT SAFE.ASCII(b'\xc3\xa9')",
            "SAFE with function ascii is not supported.",
        ),
        ("SELECT SAFE.ASCII('a')", ACCEPTED),
        ("SELECT SAFE.ASCII(NULL)", ACCEPTED),
        (
            "CREATE VIEW sq_scratch.zz_safe_ascii_v AS SELECT SAFE.ASCII(b'a') AS c",
            ACCEPTED,
        ),
        ("CREATE FUNCTION sq_scratch.zz_safe_ascii_f() AS (SAFE.ASCII(b'a'))", ACCEPTED),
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
    assert_outcomes(&[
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
    assert_outcomes(&[
        ("SELECT HLL_COUNT.INIT(x) OVER () FROM UNNEST([1]) x", ACCEPTED),
        ("SELECT HLL_COUNT.MERGE(b) OVER () FROM UNNEST([b'a']) b", ACCEPTED),
        ("SELECT HLL_COUNT.MERGE_PARTIAL(b) OVER () FROM UNNEST([b'a']) b", ACCEPTED),
        ("SELECT `hll_count.init`(x) OVER () FROM UNNEST([1]) x", ACCEPTED),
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
