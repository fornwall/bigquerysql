use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_resolves, assert_service_replies, assert_upstream_replies,
    err,
};
use bigquerysql::AnalysisKind;

const NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in aggregate functions.";
const NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in aggregate functions.";
const RANGE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in RANGE clauses of analytic functions.";
const RANGE_NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in RANGE clauses of analytic functions.";

#[test]
fn a_resolved_where_modifier_must_be_a_visible_bool() {
    use bigquerysql::Type;
    use bigquerysql::resolved::{
        self as r,
        visit::{NodeMut, VisitableMut},
    };

    for sql in [
        "SELECT SUM(Key) FROM KeyValue",
        "SELECT SUM(Key) OVER () FROM KeyValue",
    ] {
        for (ty, expected) in [
            (Type::Int64, r::validate::ViolationKind::TypeMismatch),
            (Type::Bool, r::validate::ViolationKind::ColumnNotVisible),
        ] {
            let mut statement = analyzed(sql);
            let mut changed = 0;
            statement.for_each_node_mut(|node| {
                let slot = match node {
                    NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) => &mut call.where_expr,
                    NodeMut::Expr(r::Expr::AnalyticFunctionCall(call)) => &mut call.where_expr,
                    _ => return,
                };
                *slot = Some(Box::new(r::Expr::ColumnRef {
                    column: r::ResolvedColumn::new(1000, "missing", "predicate", ty.clone()),
                    is_correlated: false,
                }));
                changed += 1;
            });
            assert_eq!(changed, 1);
            let violations = r::validate::validate(&statement);
            assert!(
                violations
                    .iter()
                    .any(|violation| violation.kind == expected),
                "{violations:?}"
            );
        }
    }
}

#[test]
fn an_aggregate_where_modifier_is_a_bool_in_its_own_context() {
    assert_service_replies(&[
        (
            "SELECT SUM(x WHERE 1) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE \"true\") FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns STRING at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE missing) FROM UNNEST([1]) AS x",
            "Unrecognized name: missing at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE SUM(x) > 0) FROM UNNEST([1]) AS x",
            "Aggregate function SUM not allowed in WHERE modifier at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE SUM(x) OVER () > 0) FROM UNNEST([1]) AS x",
            "Analytic function not allowed in WHERE modifier at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE SUM(missing) > 0) FROM UNNEST([1]) AS x",
            "Unrecognized name: missing at [1:24]",
        ),
    ]);
}

#[test]
fn the_where_modifier_ranks_after_with_report_before_the_rest() {
    assert_service_replies(&[
        (
            "SELECT SUM(x WHERE 1 WITH REPORT) FROM UNNEST([1]) AS x",
            "WITH REPORT is not allowed for function SUM at [1:8]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold=2, privacy_unit_column=x) \
                 SUM(x WHERE 1 WITH REPORT) FROM UNNEST([1]) AS x",
            "WITH REPORT is not allowed for function SUM at [1:79]",
        ),
        (
            "SELECT SUM(x IGNORE NULLS WHERE 1) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:33]",
        ),
        (
            "SELECT SUM(x WHERE 1 ORDER BY x) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE 1 LIMIT 1) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE 1 GROUP BY x) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(SUM(x) WHERE 1) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:25]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold=2, privacy_unit_column=x) \
                 SUM(x WHERE 1) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:91]",
        ),
    ]);
}

#[test]
fn an_analytic_where_modifier_resolves_before_the_window() {
    assert_service_replies(&[
        (
            "SELECT SUM(x WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE missing) OVER () FROM UNNEST([1]) AS x",
            "Unrecognized name: missing at [1:20]",
        ),
        (
            "SELECT SUM(missing WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "Unrecognized name: missing at [1:12]",
        ),
        (
            "SELECT SUM(x WHERE SUM(x) > 0) OVER () FROM UNNEST([1]) AS x",
            "Aggregate function SUM not allowed in WHERE modifier at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE SUM(x) OVER () > 0) OVER () FROM UNNEST([1]) AS x",
            "Analytic function not allowed in WHERE modifier at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE 1) OVER missing FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT SUM(x WHERE 1) OVER (ORDER BY missing) FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
        ),
        (
            "SELECT COUNT(* WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:22]",
        ),
        (
            "SELECT ROW_NUMBER(WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "WHERE modifier is not supported for non-aggregate function calls at [1:19]",
        ),
        (
            "SELECT FIRST_VALUE(x WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "WHERE modifier is not supported for non-aggregate function calls at [1:22]",
        ),
        (
            "SELECT PERCENTILE_CONT(x, 0.5 WHERE 1) OVER () FROM UNNEST([1]) AS x",
            "WHERE modifier should return type BOOL, but returns INT64 at [1:37]",
        ),
        (
            "SELECT PERCENTILE_DISC(x, 0.5 WHERE missing) OVER () FROM UNNEST([1]) AS x",
            "Unrecognized name: missing at [1:37]",
        ),
    ]);
}

#[test]
fn an_ordered_limited_aggregate_may_sort_by_an_unselected_column() {
    assert_resolves(&["SELECT ARRAY_CONCAT_AGG([Key] ORDER BY Value LIMIT 1) FROM KeyValue"]);
}

#[test]
fn an_aggregate_refuses_an_over_clause_or_an_analytic_having() {
    assert_upstream_replies(&[
        (
            "SELECT GROUPING(x) OVER () FROM UNNEST([1, 2]) AS x GROUP BY x",
            "ERROR: Aggregate function GROUPING does not support an OVER clause [at 1:8]",
        ),
        (
            "SELECT ARRAY_AGG(Key HAVING MAX RANK() OVER \
             (PARTITION BY Value ORDER BY Value)) FROM KeyValue",
            "ERROR: Analytic functions cannot be arguments to aggregate functions [at 1:8]",
        ),
    ]);
}

#[test]
fn an_analytic_refusal_spells_its_function_three_ways() {
    assert_service_replies(&[
        (
            "SELECT COUNT(* RESPECT NULLS) OVER () FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             COUNT(*) at [1:8]",
        ),
        (
            "SELECT SUM(x RESPECT NULLS) OVER () FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function SUM at [1:8]",
        ),
        (
            "SELECT SAFE.COUNT(*) FROM (SELECT 1 AS x)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "SELECT STDDEV(x IGNORE NULLS) OVER () FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             STDDEV at [1:8]",
        ),
        (
            "SELECT VARIANCE(x IGNORE NULLS) OVER () FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             VARIANCE at [1:8]",
        ),
        (
            "SELECT STDDEV_SAMP(x IGNORE NULLS) OVER () FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             STDDEV_SAMP at [1:8]",
        ),
        (
            "SELECT VAR_SAMP(x IGNORE NULLS) OVER () FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
             VAR_SAMP at [1:8]",
        ),
    ]);
}

#[test]
fn an_aggregate_over_a_window_refuses_null_handling_after_resolution() {
    // dry runs against bigquerytest-503519, 2026-12-08: the resolver admits the modifier on
    // ARRAY_AGG and APPROX_QUANTILES, which BigQuery refuses over a window unpositioned, after
    // DISTINCT and even in a column nobody reads; the analytic-only functions keep it
    const ARRAY_AGG: &str =
        "Analytic function array_agg does not support IGNORE NULLS or RESPECT NULLS.";
    assert_service_replies(&[
        (
            "SELECT ARRAY_AGG(x IGNORE NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            ARRAY_AGG,
        ),
        (
            "SELECT ARRAY_AGG(x RESPECT NULLS) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            ARRAY_AGG,
        ),
        (
            "SELECT Array_Agg(x IGNORE NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            ARRAY_AGG,
        ),
        (
            "SELECT (x).ARRAY_AGG(IGNORE NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            ARRAY_AGG,
        ),
        (
            "SELECT APPROX_QUANTILES(x, 2 RESPECT NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            "Analytic function approx_quantiles does not support IGNORE NULLS or RESPECT NULLS.",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT x IGNORE NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            "Analytic function array_agg does not support DISTINCT.",
        ),
        (
            "SELECT 1 AS o FROM (SELECT ARRAY_AGG(x IGNORE NULLS) OVER () AS a FROM \
             UNNEST([1, 2]) AS x)",
            ARRAY_AGG,
        ),
        (
            "CREATE TABLE sq_scratch.zz_nh_t AS SELECT ARRAY_AGG(x IGNORE NULLS) OVER () AS a \
             FROM UNNEST([1, 2]) AS x",
            ARRAY_AGG,
        ),
        (
            "CREATE VIEW sq_scratch.zz_nh_v AS SELECT ARRAY_AGG(x IGNORE NULLS) OVER () AS a \
             FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ARRAY_AGG(x IGNORE NULLS) FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT APPROX_QUANTILES(x, 2 IGNORE NULLS) FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT FIRST_VALUE(x IGNORE NULLS) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT NTH_VALUE(x, 1 RESPECT NULLS) OVER (ORDER BY x) FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT PERCENTILE_DISC(x, 0.5 IGNORE NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT PERCENTILE_CONT(x, 0.5 RESPECT NULLS) OVER () FROM UNNEST([1, 2]) AS x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_window_clause_answers_before_the_null_handling_modifier() {
    assert_service_replies(&[
        (
            "SELECT SUM(x IGNORE NULLS) OVER (ORDER BY CAST(NULL AS JSON)) \
             FROM (SELECT 1 AS x)",
            "Ordering by expressions of type JSON is not allowed at [1:43]",
        ),
        (
            "SELECT SUM(x IGNORE NULLS) OVER (PARTITION BY CAST(NULL AS JSON)) \
             FROM (SELECT 1 AS x)",
            "Partitioning by expressions of type JSON is not allowed at [1:47]",
        ),
        (
            "SELECT SUM(x IGNORE NULLS) OVER (ORDER BY y ROWS BETWEEN -1 PRECEDING \
             AND CURRENT ROW) FROM (SELECT 1 AS x, 2 AS y)",
            "Window framing expression cannot evaluate to a negative value at [1:58]",
        ),
        (
            "SELECT SUM(x IGNORE NULLS) OVER (RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) \
             FROM (SELECT 1 AS x)",
            "A RANGE-based window including an OFFSET PRECEDING or OFFSET FOLLOWING \
             window frame boundary requires an ORDER BY at [1:34]",
        ),
    ]);
}

#[test]
fn an_aggregate_null_handling_refusal_is_lower_case() {
    assert_service_replies(&[
        (
            "SELECT SUM(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function sum at [1:8]",
        ),
        (
            "SELECT SUM(x RESPECT NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function sum at [1:8]",
        ),
        (
            "SELECT MIN(x IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function min at [1:8]",
        ),
        (
            "SELECT COUNT(* IGNORE NULLS) FROM (SELECT 1 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
             $count_star at [1:8]",
        ),
        (
            "SELECT STDDEV(x IGNORE NULLS) FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function stddev \
             at [1:8]",
        ),
        (
            "SELECT VARIANCE(x IGNORE NULLS) FROM (SELECT 1.0 AS x)",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function variance \
             at [1:8]",
        ),
    ]);
}

#[test]
fn aggregate_modifier_checks_keep_upstreams_order() {
    assert_service_replies(&[
        (
            "SELECT SUM(x IGNORE NULLS ORDER BY x) FROM (SELECT 1 AS x)",
            "Aggregate function SUM does not support ORDER BY in arguments at [1:27]",
        ),
        (
            "SELECT SUM(x IGNORE NULLS LIMIT 1) FROM (SELECT 1 AS x)",
            "Aggregate function SUM does not support LIMIT in arguments at [1:27]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) WHERE SUM(x IGNORE NULLS) = 1",
            "Aggregate function SUM not allowed in WHERE clause at [1:37]",
        ),
        (
            "SELECT SUM(nosuch IGNORE NULLS) FROM (SELECT 1 AS x)",
            "Unrecognized name: nosuch at [1:12]",
        ),
    ]);
}

#[test]
fn one_sentence_names_each_modifier_an_aggregate_refuses() {
    assert_service_replies(&[
        (
            "SELECT GROUPING(DISTINCT x) FROM (SELECT 1 AS x) GROUP BY x",
            "Aggregate function GROUPING does not support DISTINCT in arguments at [1:8]",
        ),
        (
            "SELECT GROUPING(x HAVING MAX x) FROM (SELECT 1 AS x) GROUP BY x",
            "Aggregate function GROUPING does not support HAVING in arguments at [1:19]",
        ),
        (
            "SELECT SUM(x ORDER BY x) FROM (SELECT 1 AS x)",
            "Aggregate function SUM does not support ORDER BY in arguments at [1:14]",
        ),
        (
            "SELECT SUM(x LIMIT 1) FROM (SELECT 1 AS x)",
            "Aggregate function SUM does not support LIMIT in arguments at [1:14]",
        ),
        (
            "SELECT ARRAY_AGG(x LIMIT 1 OFFSET 2) FROM (SELECT 1 AS x)",
            "Aggregate function ARRAY_AGG does not support OFFSET in arguments at [1:35]",
        ),
        (
            "SELECT COUNT(* LIMIT 1) FROM (SELECT 1 AS x)",
            "Aggregate function COUNT(*) does not support LIMIT in arguments at [1:16]",
        ),
    ]);
}

#[test]
fn an_aggregate_order_by_takes_only_default_null_orders() {
    // GoogleSQL accepts all four null orders; the rule is BigQuery's alone
    #[rustfmt::skip]
    assert_service_replies(
        &[
            ("SELECT ARRAY_AGG(x ORDER BY x) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            ("SELECT ARRAY_AGG(x ORDER BY x ASC) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            ("SELECT ARRAY_AGG(x ORDER BY x DESC) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            (
                "SELECT ARRAY_AGG(x ORDER BY x NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT ARRAY_AGG(x ORDER BY x NULLS LAST) FROM UNNEST([3, NULL, 1]) x", NULLS_LAST),
            (
                "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                NULLS_LAST,
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                NULLS_FIRST,
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x DESC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT STRING_AGG(CAST(x AS STRING) ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
                NULLS_LAST,
            ),
            (
                "SELECT STRING_AGG(CAST(x AS STRING) ORDER BY x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
                NULLS_FIRST,
            ),
            (
                "SELECT STRING_AGG(CAST(x AS STRING) ORDER BY x ASC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT STRING_AGG(CAST(x AS STRING) ORDER BY x DESC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT STRING_AGG(CAST(x AS STRING), ',' ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
                NULLS_LAST,
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY b ASC NULLS LAST) \
                 FROM (SELECT [1] AS a, 1 AS b UNION ALL SELECT [2, 3], 2)",
                NULLS_LAST,
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY b DESC NULLS FIRST) \
                 FROM (SELECT [1] AS a, 1 AS b UNION ALL SELECT [2, 3], 2)",
                NULLS_FIRST,
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY b ASC NULLS FIRST) \
                 FROM (SELECT [1] AS a, 1 AS b UNION ALL SELECT [2, 3], 2)",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY b DESC NULLS LAST) \
                 FROM (SELECT [1] AS a, 1 AS b UNION ALL SELECT [2, 3], 2)",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY x ASC NULLS LAST LIMIT 2) \
                 FROM UNNEST([3, NULL, 1]) x",
                NULLS_LAST,
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY x NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                NULLS_LAST,
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x \
                 GROUP BY x",
                NULLS_LAST,
            ),
        ],
    );
}

#[test]
fn the_null_order_rule_stops_at_the_in_call_order_by() {
    assert_service_replies(&[
        (
            "SELECT x FROM UNNEST([3, NULL, 1]) x ORDER BY x NULLS LAST",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT x FROM UNNEST([3, NULL, 1]) x ORDER BY x DESC NULLS FIRST",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ROW_NUMBER() OVER (ORDER BY x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_range_frame_takes_only_default_null_orders() {
    // the frame decides, not its offsets: the same offsets spelled ROWS are accepted
    #[rustfmt::skip]
    assert_service_replies(
        &[
            ("SELECT SUM(x) OVER (ORDER BY x) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            ("SELECT SUM(x) OVER (ORDER BY x ASC) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            ("SELECT SUM(x) OVER (ORDER BY x DESC) FROM UNNEST([3, NULL, 1]) x", ACCEPTED_OUTRIGHT),
            (
                "SELECT SUM(x) OVER (ORDER BY x NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_FIRST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS FIRST RANGE BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST RANGE BETWEEN UNBOUNDED PRECEDING \
                 AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST RANGE BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_FIRST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS LAST RANGE BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST RANGE BETWEEN UNBOUNDED PRECEDING \
                 AND UNBOUNDED FOLLOWING) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST RANGE BETWEEN 1 PRECEDING AND \
                 CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST RANGE BETWEEN 1 PRECEDING AND \
                 2 FOLLOWING) FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_FIRST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST RANGE 2 PRECEDING) \
                 FROM UNNEST([3, NULL, 1]) x",
                RANGE_NULLS_LAST,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS FIRST ROWS BETWEEN UNBOUNDED PRECEDING \
                 AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST ROWS BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING \
                 AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS 2 PRECEDING) \
                 FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST ROWS BETWEEN 1 PRECEDING AND \
                 2 FOLLOWING) FROM UNNEST([3, NULL, 1]) x",
                ACCEPTED_OUTRIGHT,
            ),
        ],
    );
}

#[test]
fn the_range_null_order_rule_reaches_only_framing_analytics() {
    // a framing call defaults to `RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW`; numbering
    // and navigation functions take no frame
    assert_service_replies(&[
        (
            "SELECT AVG(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT AVG(x) OVER (ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT AVG(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING \
                 AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT COUNT(*) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT MIN(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT MAX(x) OVER (ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT FIRST_VALUE(x) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT FIRST_VALUE(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT LAST_VALUE(x) OVER (ORDER BY x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT LAST_VALUE(x) OVER (ORDER BY x ASC NULLS LAST RANGE BETWEEN CURRENT ROW \
                 AND UNBOUNDED FOLLOWING) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT NTH_VALUE(x, 1) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(x) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT STRING_AGG(CAST(x AS STRING)) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT ANY_VALUE(x) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT BIT_AND(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT LOGICAL_AND(x > 1) OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT STDDEV(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT COUNTIF(x > 1) OVER (ORDER BY x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT RANK() OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT DENSE_RANK() OVER (ORDER BY x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT PERCENT_RANK() OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT CUME_DIST() OVER (ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT NTILE(2) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT LEAD(x) OVER (ORDER BY x DESC NULLS FIRST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_match_recognize_ordering_has_no_range_frame() {
    // MatchRecognizeScan carries an AnalyticFunctionGroup too, but without a window frame
    assert_service_replies(&[
        (
            "SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x DESC NULLS FIRST \
                 MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x ASC NULLS LAST \
                 MEASURES SUM(x) AS c PATTERN (a) DEFINE a AS TRUE)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn the_range_null_order_rule_answers_for_the_first_offender() {
    // the first offending key of the first RANGE-framed window; a ROWS-framed offender is skipped,
    // and neither the key's type nor the input's nullability matters
    assert_service_replies(&[
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS FIRST, x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST, x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST, x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST ROWS BETWEEN UNBOUNDED \
                 PRECEDING AND CURRENT ROW) AS a, SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS b \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, SUM(x) OVER (ORDER BY x \
                 ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS b \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (PARTITION BY x ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x \
                 GROUP BY x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(SUM(x)) OVER (ORDER BY SUM(x) ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS STRING) ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM (SELECT 1 AS x)",
            RANGE_NULLS_LAST,
        ),
    ]);
}

#[test]
fn the_null_order_rule_answers_for_the_first_offender() {
    assert_service_replies(&[
        (
            "SELECT ARRAY_AGG(x ORDER BY x DESC NULLS FIRST, x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            NULLS_FIRST,
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST, x DESC NULLS FIRST) \
                 FROM UNNEST([3, NULL, 1]) x",
            NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS FIRST, x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, \
                 ARRAY_AGG(x ORDER BY x DESC NULLS FIRST) AS b FROM UNNEST([3, NULL, 1]) x",
            NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x DESC NULLS FIRST) AS a, \
                 ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x",
            NULLS_FIRST,
        ),
    ]);
}

#[test]
fn the_null_order_rule_ranks_below_safe_and_above_having() {
    // a composite DISTINCT argument never meets this rule: the resolver refuses its ORDER BY first
    assert_service_replies(&[
        (
            "SELECT SAFE.ARRAY_AGG(x ORDER BY x NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            "SAFE is unsupported with aggregate function array_agg",
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MAX x ORDER BY x ASC NULLS LAST) \
                 FROM UNNEST([3, NULL, 1]) x",
            NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MAX x) FROM UNNEST([3, NULL, 1]) x",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
    ]);
}

#[test]
fn a_stored_body_defers_the_null_order_rule() {
    // a materialized view body is evaluated at creation, a stored view body only when read
    assert_service_replies(&[
        (
            "CREATE OR REPLACE VIEW sq_scratch.agg_v AS \
                 SELECT ARRAY_AGG(x ORDER BY x NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE OR REPLACE TABLE FUNCTION sq_scratch.zz_tf() AS \
                 SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE MATERIALIZED VIEW m AS SELECT x AS k, \
                 ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a FROM t GROUP BY x",
            NULLS_LAST,
        ),
        (
            "ASSERT (SELECT COUNT(*) FROM (SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) \
                 AS a FROM UNNEST([3, NULL, 1]) x)) > 0",
            NULLS_LAST,
        ),
    ]);
}

#[test]
fn max_by_and_min_by_carry_no_modifier_at_all() {
    assert_service_replies(&[
        (
            "SELECT MAX_BY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT MIN_BY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT MAX_BY(DISTINCT x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support DISTINCT in \
                 arguments at [1:8]",
        ),
        (
            "SELECT MIN_BY(DISTINCT x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MIN_BY does not support DISTINCT in \
                 arguments at [1:8]",
        ),
        (
            "SELECT MAX_BY(x, y IGNORE NULLS) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
                 max_by at [1:8]",
        ),
        (
            "SELECT MAX_BY(x, y RESPECT NULLS) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
                 max_by at [1:8]",
        ),
        (
            "SELECT MIN_BY(x, y IGNORE NULLS) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function \
                 min_by at [1:8]",
        ),
        (
            "SELECT MAX_BY(x, y ORDER BY y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support ORDER BY in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MIN_BY(x, y ORDER BY y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MIN_BY does not support ORDER BY in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MAX_BY(x, y LIMIT 1) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support LIMIT in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MAX_BY(x, y LIMIT 0) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support LIMIT in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MAX_BY(x, y HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support HAVING in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MAX_BY(x, y HAVING MIN y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support HAVING in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MIN_BY(x, y HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MIN_BY does not support HAVING in \
                 arguments at [1:20]",
        ),
        (
            "SELECT MAX_BY(x, y) OVER () FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support an OVER clause \
                 at [1:8]",
        ),
        (
            "SELECT MAX_BY(x, y) OVER (PARTITION BY x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support an OVER clause \
                 at [1:8]",
        ),
        (
            "SELECT MIN_BY(x, y) OVER (ORDER BY x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate function BIGQUERYGOOGLESQL:MIN_BY does not support an OVER clause \
                 at [1:8]",
        ),
        (
            "SELECT MAX_BY(x, y) OVER w FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) WINDOW w AS ()",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY does not support an OVER clause \
                 at [1:8]",
        ),
        (
            "SELECT SAFE.MAX_BY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "SAFE is unsupported with aggregate function max_by",
        ),
        (
            "SELECT SAFE.MIN_BY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "SAFE is unsupported with aggregate function min_by",
        ),
        (
            "SELECT MAX_BY(1, NULL)",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY not allowed in SELECT without \
                 FROM clause at [1:8]",
        ),
        (
            "SELECT MIN_BY(1, NULL)",
            "Aggregate function BIGQUERYGOOGLESQL:MIN_BY not allowed in SELECT without \
                 FROM clause at [1:8]",
        ),
        (
            "SELECT x FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) WHERE MAX_BY(x, y) > 0",
            "Aggregate function BIGQUERYGOOGLESQL:MAX_BY not allowed in WHERE clause \
                 at [1:54]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y, 'a' AS p) PIVOT(MAX_BY(x, y) FOR p IN ('a'))",
            "Use of aggregate function BIGQUERYGOOGLESQL:MAX_BY as PIVOT expression is not \
                 supported at [1:55]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, 2 AS y, 'a' AS p) PIVOT(MIN_BY(x, y) FOR p IN ('a'))",
            "Use of aggregate function BIGQUERYGOOGLESQL:MIN_BY as PIVOT expression is not \
                 supported at [1:55]",
        ),
    ]);
}

#[test]
fn count_star_distinct_is_refused_in_aggregate_and_analytic_calls() {
    for sql in [
        "SELECT COUNT(DISTINCT *) FROM UNNEST([1])",
        "SELECT COUNT(DISTINCT *) OVER () FROM UNNEST([1])",
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            "COUNT(*) cannot be used with DISTINCT at [1:8]",
            "for `{sql}`"
        );
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::InvalidClause),
            "for `{sql}`"
        );
    }
}
