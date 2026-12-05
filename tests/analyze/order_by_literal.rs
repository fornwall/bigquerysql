use super::{assert_service_replies_with_evidence, err, resolved, resolved_with};
use bigquerysql::{AnalyzeOptions, Error, QueryParameters, Type};

#[test]
fn ordering_by_a_composite_value_follows_its_orderability() {
    let e = err("SELECT st FROM nested ORDER BY st");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "ORDER BY does not support expressions of type STRUCT<a INT64, b STRING>"),
        "{e:?}"
    );
    let e = err("SELECT arr FROM nested ORDER BY arr");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "ORDER BY does not support expressions of type ARRAY<INT64>"),
        "{e:?}"
    );
    let e = err("SELECT st FROM nested ORDER BY 1");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "ORDER BY does not support expressions of type STRUCT<a INT64, b STRING>"),
        "{e:?}"
    );
    for sql in [
        "SELECT x FROM t ORDER BY [1, 2]",
        "SELECT x FROM t ORDER BY (1, 2)",
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. }
                if message == "Cannot ORDER BY literal values"),
            "{sql}: {e:?}"
        );
    }
}

#[test]
fn an_aggregates_order_by_literal_is_refused_where_a_query_levels_is() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY '2020-01-01') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY NULL) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY TRUE) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 1.5) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 3.0) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY b'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY r'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY [1,2]) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY STRUCT(1)) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY ('abc')) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' NULLS FIRST) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC NULLS LAST) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' LIMIT 1) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:42]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:38]",
            ),
            (
                "SELECT STRING_AGG(s ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
                "Cannot ORDER BY literal values at [1:30]",
            ),
            (
                "SELECT STRING_AGG(s, ',' ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
                "Cannot ORDER BY literal values at [1:35]",
            ),
            (
                "SELECT STRING_AGG(DISTINCT s ORDER BY 'abc') FROM UNNEST(['a','b']) AS s",
                "Cannot ORDER BY literal values at [1:39]",
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY 'abc') FROM UNNEST([STRUCT([1] AS a)])",
                "Cannot ORDER BY literal values at [1:36]",
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY NULL) FROM UNNEST([STRUCT([1] AS a)])",
                "Cannot ORDER BY literal values at [1:36]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x, 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:32]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc', x) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc', 1) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 1, 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:32]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' DESC, 0) FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT (SELECT ARRAY_AGG(y ORDER BY 'abc') FROM UNNEST([1,2]) AS y) FROM UNNEST([1]) AS x",
                "Cannot ORDER BY literal values at [1:37]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x GROUP BY ()",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x HAVING TRUE",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x UNION ALL SELECT ARRAY_AGG(y) FROM UNNEST([3]) AS y",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "CREATE OR REPLACE VIEW sq_scratch.v AS SELECT ARRAY_AGG(x ORDER BY 'abc') AS a FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:68]",
            ),
        ],
        "an aggregate's ORDER BY reaches the same classification a query-level ORDER BY \
         does — upstream `ResolveOrderingExprs` — so an untyped literal that is not a \
         positive INT64 is refused at the ordering expression, whatever aggregate, \
         modifier or enclosing query block it is written in (dry runs 2026-08-01)",
    );
}

#[test]
fn an_aggregates_order_by_ordinal_is_range_checked_before_it_is_refused_as_an_index() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT ARRAY_AGG(x ORDER BY 1) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 2) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 1 DESC) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY (1)) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 9223372036854775807) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY 1) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
            ),
            (
                "SELECT STRING_AGG(s ORDER BY 1) FROM UNNEST(['a','b']) AS s",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:21]",
            ),
            (
                "SELECT ARRAY_CONCAT_AGG(a ORDER BY 1) FROM UNNEST([STRUCT([1] AS a)])",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:27]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY JSON '1', 1) FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 1, JSON '1') FROM UNNEST([1,2]) AS x",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 0) FROM UNNEST([1,2]) AS x",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY -1) FROM UNNEST([1,2]) AS x",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : -1 at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY ((0))) FROM UNNEST([1,2]) AS x",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY 0) FROM UNNEST([1,2]) AS x",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:38]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 0, 'abc') FROM UNNEST([1,2]) AS x",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:29]",
            ),
        ],
        "the range check belongs to the shared classification and names the ordering \
         expression; the index refusal is a second pass over every classified item and \
         names the whole ORDER BY (dry runs 2026-08-01)",
    );
}

#[test]
fn an_aggregates_order_by_literal_answers_before_distinct_collate_and_orderability() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT SUM(x ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
                "Aggregate function SUM does not support ORDER BY in arguments at [1:14]",
            ),
            (
                "SELECT COUNTIF(x > 0 ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
                "Aggregate function COUNTIF does not support ORDER BY in arguments at [1:22]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') OVER () FROM UNNEST([1,2]) AS x",
                "ORDER BY in arguments is not supported on analytic functions at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc') OVER (ORDER BY x) FROM UNNEST([1,2]) AS x",
                "ORDER BY in arguments is not supported on analytic functions at [1:20]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc' COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x COLLATE 'und:ci', 'abc') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:49]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY 'abc', x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "Cannot ORDER BY literal values at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "COLLATE is not supported at [1:31]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY JSON '1' COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "COLLATE is not supported at [1:38]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "COLLATE is not supported at [1:40]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY JSON '1') FROM UNNEST([1,2]) AS x",
                "ORDER BY does not support expressions of type JSON at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x, JSON '1') FROM UNNEST([1,2]) AS x",
                "ORDER BY does not support expressions of type JSON at [1:32]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, 1) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY 1, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "Aggregate functions do not allow ORDER BY by index in arguments at [1:29]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, 'abc') FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "Cannot ORDER BY literal values at [1:41]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:38]",
            ),
            (
                "SELECT STRING_AGG(DISTINCT s ORDER BY s COLLATE 'und:ci', t) FROM UNNEST([STRUCT('a' AS s, 'b' AS t)])",
                "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:59]",
            ),
            (
                "SELECT STRING_AGG(DISTINCT s ORDER BY t, s COLLATE 'und:ci') FROM UNNEST([STRUCT('a' AS s, 'b' AS t)])",
                "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:39]",
            ),
            (
                "SELECT ARRAY_AGG(DISTINCT x ORDER BY y, JSON '1') FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
                "An aggregate function that has both DISTINCT and ORDER BY arguments can only ORDER BY expressions that are arguments to the function at [1:38]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x, x COLLATE 'und:ci', JSON '1') FROM UNNEST([1,2]) AS x",
                "COLLATE is not supported at [1:34]",
            ),
            (
                "SELECT ARRAY_AGG(x ORDER BY x, JSON '1', x COLLATE 'und:ci') FROM UNNEST([1,2]) AS x",
                "ORDER BY does not support expressions of type JSON at [1:32]",
            ),
        ],
        "upstream resolves an aggregate ORDER BY in passes — classify every item, then \
         refuse an index, then DISTINCT, then COLLATE and orderability per item — and \
         the whole-clause rules answer before any of them (dry runs 2026-08-01)",
    );
}

#[test]
fn a_query_level_order_by_literal_keeps_the_positions_the_service_reports() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT x FROM UNNEST([1,2]) AS x ORDER BY NULL",
                "Cannot ORDER BY literal values at [1:43]",
            ),
            (
                "SELECT x FROM UNNEST([1,2]) AS x ORDER BY TRUE",
                "Cannot ORDER BY literal values at [1:43]",
            ),
            (
                "SELECT x FROM UNNEST([1,2]) AS x ORDER BY STRUCT(1)",
                "Cannot ORDER BY literal values at [1:43]",
            ),
            (
                "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc' COLLATE 'und:ci'",
                "Cannot ORDER BY literal values at [1:43]",
            ),
            (
                "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 0",
                "ORDER BY column number item is out of range. Column numbers must be greater than or equal to one. Found : 0 at [1:43]",
            ),
            (
                "SELECT COUNT(*) FROM UNNEST([1,2]) AS x ORDER BY 'abc'",
                "Cannot ORDER BY literal values at [1:50]",
            ),
            (
                "SELECT x FROM UNNEST([1,2]) AS x GROUP BY x ORDER BY 'abc'",
                "Cannot ORDER BY literal values at [1:54]",
            ),
            (
                "SELECT DISTINCT x FROM UNNEST([1,2]) AS x ORDER BY 'abc'",
                "Cannot ORDER BY literal values at [1:52]",
            ),
            (
                "SELECT 1 AS x UNION ALL SELECT 2 ORDER BY 'abc'",
                "Cannot ORDER BY literal values at [1:43]",
            ),
            (
                "SELECT * FROM (SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc')",
                "Cannot ORDER BY literal values at [1:58]",
            ),
            (
                "WITH t AS (SELECT x FROM UNNEST([1,2]) AS x ORDER BY 'abc') SELECT * FROM t",
                "Cannot ORDER BY literal values at [1:54]",
            ),
        ],
        "the query-level slot reaches the same classification through every clause that \
         owns an ORDER BY — plain, grouped, DISTINCT, a set operation tail, a \
         subquery and a CTE (dry runs 2026-08-01)",
    );
}

#[test]
fn the_ordering_slots_a_literal_stays_legal_in_keep_resolving() {
    for sql in [
        "SELECT ARRAY_AGG(x ORDER BY x) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY DATE '2020-01-01') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY DATETIME '2020-01-01') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY NUMERIC '1') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY INTERVAL 1 DAY) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST(1 AS INT64)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST('abc' AS STRING)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CAST(NULL AS INT64)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY 1+1) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY x + 0) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY 'a' || 'b') FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY NOT TRUE) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY IF(TRUE, 1, 2)) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY CURRENT_DATE()) FROM UNNEST([1,2]) AS x",
        "SELECT ARRAY_AGG(x ORDER BY (SELECT 1)) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY NULL) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 1) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (ORDER BY 'abc' DESC) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 1) FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER (PARTITION BY 'a' ORDER BY 'abc') FROM UNNEST([1,2]) AS x",
        "SELECT SUM(x) OVER w FROM UNNEST([1,2]) AS x WINDOW w AS (ORDER BY 'abc')",
        "SELECT x FROM UNNEST([1,2]) AS x QUALIFY ROW_NUMBER() OVER (ORDER BY 'abc') = 1",
        "SELECT x FROM UNNEST([1,2]) AS x ORDER BY 1",
        "SELECT DISTINCT x FROM UNNEST([1,2]) AS x ORDER BY 1",
        "SELECT 1 AS x UNION ALL SELECT 2 ORDER BY 1",
    ] {
        assert!(
            !resolved(sql).is_empty(),
            "the service resolves this (dry runs 2026-08-01): an explicitly typed \
             literal, an unfolded expression and an ordinal are not what the rule \
             catches, and a window ORDER BY or PARTITION BY has no such rule at all, \
             so reaching any of them would be a wrong rejection: {sql}"
        );
    }
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for sql in [
        "SELECT ARRAY_AGG(x ORDER BY @p) FROM UNNEST([1,2]) AS x",
        "SELECT x FROM UNNEST([1,2]) AS x ORDER BY @p",
    ] {
        assert!(
            resolved_with(sql, &string_p).contains("Parameter(@p)"),
            "a query parameter is not a literal in either ordering slot, and the \
             service resolves both (dry runs 2026-08-01): {sql}"
        );
    }
}
