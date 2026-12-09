use super::{ACCEPTED, assert_divergences, assert_outcomes};

#[test]
fn with_recursive_refuses_a_depth_modifier() {
    assert_outcomes(&[(
        "WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT a + 1 FROM q) \
         WITH DEPTH AS d BETWEEN 1 AND 3 SELECT * FROM q",
        "Recursion depth modifier is not supported at [1:67]",
    )]);
}

// The enclosure ranked first in set_op.rs's IN_REFUSAL_PRIORITY answers, not the one the walk
// reaches first. These are the adjacent pairs BigQuery can adjudicate: NestedWithEntry over
// SubqueryExpr, and OrderBy over Limit.
#[test]
fn the_highest_ranked_enclosure_is_reported_for_a_nested_recursive_reference() {
    assert_outcomes(&[
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (WITH x AS (SELECT n FROM t) SELECT n FROM x))) \
                 SELECT * FROM t",
            "Table 't' must not be recursively referenced from inside an inner recursive \
                 query at [1:94]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (SELECT n FROM t ORDER BY n))) SELECT * FROM t",
            "A recursive reference from inside an expression subquery is not allowed at [1:83]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (SELECT n FROM t LIMIT 10))) SELECT * FROM t",
            "A recursive reference from inside an expression subquery is not allowed at [1:83]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t ORDER BY n) UNION DISTINCT SELECT 1)) \
                 SELECT * FROM t",
            "A subquery containing a recursive reference must not use INTERSECT, UNION, \
                 or EXCEPT with the DISTINCT modifier at [1:90]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t LIMIT 10) UNION DISTINCT SELECT 1)) \
                 SELECT * FROM t",
            "A subquery containing a recursive reference must not use INTERSECT, UNION, \
                 or EXCEPT with the DISTINCT modifier at [1:90]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t ORDER BY n) LIMIT 10)) SELECT * FROM t",
            "A subquery containing a recursive reference must not contain an ORDER BY \
                 clause at [1:90]",
        ),
    ]);
}

// GoogleSQL resolves a recursive UNION DISTINCT; BigQuery refuses it unpositioned. A term that
// never references itself and a UNION DISTINCT inside the seed build no RecursiveScan; a stored
// view body is exempt where a CTAS is not; the nesting refusal outranks this one, and this one
// outranks the TABLESAMPLE, SAFE-aggregate and null-order rules.
#[test]
fn a_recursive_union_distinct_is_refused() {
    const ONLY_UNION_ALL: &str = "Only UNION ALL is supported for WITH RECURSIVE.";
    const NESTED: &str = "WITH RECURSIVE is only allowed at the top level of the SELECT, \
        CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.";
    assert_outcomes(&[
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ONLY_UNION_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT 2) SELECT * FROM t",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE t AS ((SELECT 1 AS n UNION DISTINCT SELECT 2) \
             UNION ALL SELECT n + 1 FROM t WHERE n < 3) SELECT * FROM t",
            ACCEPTED,
        ),
        (
            "CREATE OR REPLACE TABLE sq_scratch.rec_t AS \
             WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ONLY_UNION_ALL,
        ),
        (
            "CREATE OR REPLACE VIEW sq_scratch.rec_v AS \
             WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ACCEPTED,
        ),
        (
            "SELECT * FROM (WITH RECURSIVE t AS \
             (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) SELECT * FROM t)",
            NESTED,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3), \
             u AS (SELECT * FROM (WITH RECURSIVE v AS \
             (SELECT 1 AS m UNION ALL SELECT m + 1 FROM v WHERE m < 3) SELECT * FROM v)) \
             SELECT * FROM t, u",
            NESTED,
        ),
        (
            "CREATE OR REPLACE TABLE FUNCTION sq_scratch.zz_tf2() AS \
             WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT n FROM t",
            NESTED,
        ),
        (
            "CREATE OR REPLACE TABLE FUNCTION sq_scratch.zz_tf3() AS \
             WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 3) \
             SELECT n FROM t",
            NESTED,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t TABLESAMPLE BERNOULLI (10 PERCENT)",
            ONLY_UNION_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT SAFE.SUM(n) FROM t",
            ONLY_UNION_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT ARRAY_AGG(n ORDER BY n NULLS LAST) FROM t",
            ONLY_UNION_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 3) \
             SELECT ARRAY_AGG(n ORDER BY n NULLS LAST) FROM t",
            "NULLS LAST not supported with ascending sort order in aggregate functions.",
        ),
    ]);
}

const NESTED_RECURSIVE: &str = "WITH RECURSIVE is only allowed at the top level of the SELECT, \
    CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.";

#[test]
fn with_recursive_is_accepted_at_the_top_of_a_statement() {
    assert_outcomes(&[
        (
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r ORDER BY n LIMIT 3",
            ACCEPTED,
        ),
        (
            "(WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r)",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) (SELECT n \
                FROM r)",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE a AS (SELECT 1 AS n UNION ALL SELECT n FROM a WHERE false), b AS \
                (SELECT n FROM a) SELECT n FROM b",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_ctas AS WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_cols (n INT64) AS WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_wr_view AS WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_wr_vcols (n) AS WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_wr_view3 AS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r)",
            ACCEPTED,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_wr_mv AS WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            NESTED_RECURSIVE,
        ),
        (
            "EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', format='CSV') AS WITH RECURSIVE r AS \
                (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn nested_with_recursive_is_refused() {
    assert_outcomes(&[
        (
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM sq_scratch.gt_person WHERE EXISTS (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT ARRAY(WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r) AS a",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM UNNEST([1]) AS u JOIN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r) AS q ON u = q.n",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT CASE WHEN true THEN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r LIMIT 1) END AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT 1 AS n UNION ALL (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "WITH w AS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r) SELECT n FROM w",
            NESTED_RECURSIVE,
        ),
        (
            "WITH RECURSIVE outer_r AS (SELECT 1 AS n UNION ALL SELECT n FROM outer_r WHERE \
                false), inner_holder AS (WITH RECURSIVE q AS (SELECT 1 AS m UNION ALL SELECT m \
                FROM q WHERE false) SELECT m FROM q) SELECT n FROM outer_r",
            NESTED_RECURSIVE,
        ),
        (
            "WITH RECURSIVE outer_r AS (SELECT 1 AS n UNION ALL SELECT (WITH RECURSIVE inner_r AS \
                (SELECT 1 AS m UNION ALL SELECT m FROM inner_r WHERE false) SELECT m FROM inner_r \
                LIMIT 1) FROM outer_r WHERE false) SELECT n FROM outer_r",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE VIEW sq_scratch.zz_wr_view2 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_ctas2 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n \
                UNION ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT 1 AS n |> WHERE (WITH RECURSIVE r AS (SELECT 1 AS m UNION ALL SELECT m FROM r \
                WHERE false) SELECT m FROM r LIMIT 1) = 1",
            NESTED_RECURSIVE,
        ),
        (
            "WITH RECURSIVE t1 AS (SELECT * FROM t2), t2 AS (WITH RECURSIVE t2 AS (SELECT 1) \
                SELECT * FROM t2) SELECT * FROM t1",
            NESTED_RECURSIVE,
        ),
        (
            "WITH RECURSIVE t1 AS (SELECT 1 AS n UNION ALL (WITH RECURSIVE t2 AS (SELECT 1 AS n \
                UNION ALL SELECT n + 1 FROM t2) SELECT t1.n FROM t1 CROSS JOIN t2)) SELECT * FROM \
                t1",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT (WITH r AS (SELECT 1 AS n) SELECT n FROM r LIMIT 1) AS x",
            ACCEPTED,
        ),
        (
            "SELECT * FROM (WITH r AS (SELECT 1 AS n) SELECT n FROM r)",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn pipe_with_recursive_is_refused_before_resolution() {
    assert_outcomes(&[
        (
            "SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT nosuch |> WITH RECURSIVE t AS (SELECT 5)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT 1 |> WITH RECURSIVE t AS (SELECT nosuch)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT 1 |> WHERE nosuch |> WITH RECURSIVE t AS (SELECT 5)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT 1 |> WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE \
                n < 3) |> CROSS JOIN t",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5))",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5) |> CROSS JOIN t)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "WITH RECURSIVE q AS (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) SELECT * FROM q",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "ASSERT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) = 1",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1), (SELECT 1 |> WITH \
                RECURSIVE t AS (SELECT 5))",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)), (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) SELECT 1) WHERE (SELECT 1 |> WITH \
                RECURSIVE t AS (SELECT 5)) = 1",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT 1 |> WITH t AS (SELECT 5) |> WITH t2 AS (SELECT 5)",
            ACCEPTED,
        ),
        (
            "WITH RECURSIVE q AS (SELECT 1 AS x) SELECT 1 |> WITH t AS (SELECT 5)",
            ACCEPTED,
        ),
        (
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) JOIN (SELECT * FROM (WITH \
                RECURSIVE q AS (SELECT 1) SELECT 1)) ON true",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT nosuch |> WITH RECURSIVE t AS (SELECT 5) |> WHERE (WITH RECURSIVE q AS \
                (SELECT 1 AS x) SELECT x FROM q) = 1",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "SELECT (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT ARRAY(WITH RECURSIVE q AS (SELECT 1) SELECT 1) AS a |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "WITH w AS (WITH RECURSIVE r AS (SELECT 1) SELECT 1) SELECT 1 |> WITH RECURSIVE t AS \
                (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT 1 FROM (SELECT 1) WHERE EXISTS (WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> \
                WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM ((WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS \
                (SELECT 5))",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM ((WITH RECURSIVE q AS (SELECT 1) SELECT 1) |> WHERE true)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT nosuch, (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) |> WITH \
                RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.t_pwr_rv AS SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) \
                SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE VIEW sq_scratch.v_pwr_rv OPTIONS(zzz_nope=1) AS SELECT 1 AS x |> WITH \
                RECURSIVE t AS (SELECT 5)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.mv_pwr_rv AS SELECT 1 AS x |> WITH RECURSIVE t \
                AS (SELECT 5)",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "CREATE APPROX VIEW sq_scratch.av_pwr AS SELECT 1 AS x |> WITH RECURSIVE t AS \
                (SELECT 5)",
            "CREATE APPROX VIEW is not supported",
        ),
    ]);
    // The table lookup answers first in both; only the not-found wording differs.
    assert_divergences(&[
        (
            "SELECT * FROM sq_scratch.no_such_table_rv |> WITH RECURSIVE t AS (SELECT 5)",
            "Table not found: sq_scratch.no_such_table_rv at [1:15]",
            "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_rv was not found in \
             location US",
        ),
        (
            "SELECT * FROM (SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)) JOIN \
                sq_scratch.no_such_table_rv ON true",
            "Table not found: sq_scratch.no_such_table_rv at [1:65]",
            "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_rv was not found in \
             location US",
        ),
    ]);
}

#[test]
fn only_persistent_routine_bodies_refuse_with_recursive() {
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.f_pwr_rv() AS ((SELECT 1 |> WITH RECURSIVE t AS \
                (SELECT 5)))",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "CREATE FUNCTION sq_scratch.f_pwr_rv2() AS ((SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1)))",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE FUNCTION sq_scratch.f_pwr_q1() AS ((SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1) |> WITH RECURSIVE t AS (SELECT 5)))",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE FUNCTION sq_scratch.f_pwr_q2() AS ((WITH RECURSIVE q AS (SELECT 1 AS x) \
                SELECT x FROM q))",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE FUNCTION sq_scratch.f_pwr_q3() AS ((SELECT nosuch, (WITH RECURSIVE q AS \
                (SELECT 1 AS x) SELECT x FROM q)))",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q1() AS (SELECT 1 AS x |> WITH RECURSIVE t \
                AS (SELECT 5))",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q2() AS (SELECT * FROM (WITH RECURSIVE q AS \
                (SELECT 1) SELECT 1))",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf_pwr_q4() AS (WITH RECURSIVE q AS (SELECT 1 AS \
                x) SELECT nosuch FROM q)",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TEMP FUNCTION f() AS ((SELECT 1 |> WITH RECURSIVE t AS (SELECT 5)))",
            ACCEPTED,
        ),
        (
            "CREATE TEMP FUNCTION f() AS ((SELECT * FROM (WITH RECURSIVE q AS (SELECT 1) \
             SELECT 1)))",
            ACCEPTED,
        ),
        (
            "CREATE TEMP TABLE FUNCTION tf() AS (SELECT 1 AS x |> WITH RECURSIVE t AS (SELECT 5))",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn with_recursive_top_level_depends_on_the_statement() {
    assert_outcomes(&[
        (
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) |> WHERE true",
            ACCEPTED,
        ),
        (
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) ORDER BY x",
            ACCEPTED,
        ),
        (
            "(WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) LIMIT 1",
            ACCEPTED,
        ),
        (
            "WITH a AS (SELECT 1) (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q)",
            ACCEPTED,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.mv_pwr_q1 AS WITH RECURSIVE q AS (SELECT 1 AS \
                x) SELECT nosuch FROM q",
            NESTED_RECURSIVE,
        ),
        (
            "ASSERT (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT nosuch FROM q) = 1",
            NESTED_RECURSIVE,
        ),
        (
            "INSERT INTO sq_scratch.gt_person SELECT * FROM (WITH RECURSIVE q AS (SELECT * FROM \
                sq_scratch.gt_person) SELECT * FROM q)",
            NESTED_RECURSIVE,
        ),
        (
            "INSERT INTO sq_scratch.gt_person WITH RECURSIVE q AS (SELECT * FROM \
                sq_scratch.gt_person) SELECT * FROM q",
            ACCEPTED,
        ),
        (
            "INSERT INTO sq_scratch.gt_person (id) VALUES ((WITH RECURSIVE q AS (SELECT 1 AS x) \
                SELECT x FROM q))",
            NESTED_RECURSIVE,
        ),
        (
            "DELETE FROM sq_scratch.gt_person WHERE EXISTS (WITH RECURSIVE q AS (SELECT 1) SELECT \
                1)",
            NESTED_RECURSIVE,
        ),
        (
            "UPDATE sq_scratch.gt_person SET name = 'a' WHERE EXISTS (SELECT * FROM (WITH \
                RECURSIVE q AS (SELECT 1) SELECT 1))",
            NESTED_RECURSIVE,
        ),
        (
            "UPDATE sq_scratch.gt_person SET name = 'a' WHERE EXISTS (SELECT 1 |> WITH RECURSIVE \
                t AS (SELECT 5))",
            "WITH RECURSIVE is not supported in pipe syntax.",
        ),
        (
            "MERGE sq_scratch.gt_person T USING (SELECT * FROM (WITH RECURSIVE q AS (SELECT 1 AS \
                id) SELECT id FROM q)) S ON T.id = S.id WHEN MATCHED THEN DELETE",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM (SELECT 1 AS y) JOIN (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x \
                FROM q) ON nosuch",
            NESTED_RECURSIVE,
        ),
    ]);
}

#[test]
fn a_nested_with_recursive_is_reported_before_resolver_errors() {
    const PARSE: &str = "Syntax error: Expected end of input but got \")\" at [1:114]";
    const NO_FROM: &str = "Query without FROM clause cannot have a WHERE clause at [1:15]";
    const LOWER_SIGNATURE: &str = "No matching signature for function LOWER\n  \
         Argument types: INT64\n  Signature: LOWER(STRING)\n    \
         Argument 1: Unable to coerce type INT64 to expected type STRING\n  \
         Signature: LOWER(BYTES)\n    \
         Argument 1: Unable to coerce type INT64 to expected type BYTES at [1:8]";
    assert_outcomes(&[
        (
            "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x, )",
            PARSE,
        ),
        ("SELECT 1 AS y WHERE true", NO_FROM),
        (
            "SELECT 1 AS y WHERE EXISTS (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT 1 AS y WHERE 1 IN (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT nosuchcol, (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE \
                false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        ("SELECT LOWER(1) AS y", LOWER_SIGNATURE),
        (
            "SELECT LOWER(1) AS y, (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' \
                FROM r WHERE false) SELECT x FROM r LIMIT 1)",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_p2 OPTIONS(zzz_nope = 1, zzz_nope = 2) AS SELECT (WITH \
                RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT (WITH RECURSIVE f() AS GROUP ROWS SELECT 1)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','nosuchcollation') AS x UNION ALL \
                SELECT x FROM r WHERE false) SELECT x FROM r LIMIT 1) AS y",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_p1 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x FROM \
                sq_scratch.gt_person TABLESAMPLE BERNOULLI (10 PERCENT)",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_p3 OPTIONS(asynchronous = true) AS SELECT (WITH \
                RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) SELECT n \
                FROM r LIMIT 1) AS x",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TABLE sq_scratch.zz_wr_p4 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION \
                ALL SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS `_PARTITIONTIME`",
            NESTED_RECURSIVE,
        ),
        (
            "CREATE TEMP TABLE zz_wr_p5 AS SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL \
                SELECT n FROM r WHERE false) SELECT n FROM r LIMIT 1) AS x",
            "Use of CREATE TEMPORARY TABLE requires a script or session",
        ),
        (
            "SELECT nope, * FROM (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r \
                WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
        (
            "SELECT * FROM (SELECT nope), (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n \
                FROM r WHERE false) SELECT n FROM r)",
            NESTED_RECURSIVE,
        ),
    ]);
    // The table lookup answers first in both; only the not-found wording differs.
    assert_divergences(&[(
        "SELECT (WITH RECURSIVE r AS (SELECT 1 AS n UNION ALL SELECT n FROM r WHERE false) \
                SELECT n FROM r LIMIT 1) AS x FROM sq_scratch.no_such_table_zz",
        "Table not found: sq_scratch.no_such_table_zz at [1:118]",
        "Not found: Table bigquerytest-503519:sq_scratch.no_such_table_zz was not found in \
             location US",
    )]);
}
