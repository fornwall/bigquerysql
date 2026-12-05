use super::{ACCEPTED_OUTRIGHT, assert_service_replies, assert_upstream_replies};

#[test]
fn with_recursive_refuses_a_depth_modifier() {
    assert_upstream_replies(&[(
        "WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT a + 1 FROM q) \
         WITH DEPTH AS d BETWEEN 1 AND 3 SELECT * FROM q",
        "ERROR: Recursion depth modifier is not supported [at 1:67]",
    )]);
}

// The enclosure ranked first in set_op.rs's IN_REFUSAL_PRIORITY answers, not the one the walk
// reaches first. These are the adjacent pairs BigQuery can adjudicate: NestedWithEntry over
// SubqueryExpr, and OrderBy over Limit.
#[test]
fn the_highest_ranked_enclosure_answers_for_a_nested_recursive_reference() {
    assert_upstream_replies(&[
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (WITH x AS (SELECT n FROM t) SELECT n FROM x))) \
                 SELECT * FROM t",
            "ERROR: Table 't' must not be recursively referenced from inside an inner recursive \
                 query [at 1:94]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (SELECT n FROM t ORDER BY n))) SELECT * FROM t",
            "ERROR: A recursive reference from inside an expression subquery is not allowed \
                 [at 1:83]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL \
                 SELECT (SELECT n FROM (SELECT n FROM t LIMIT 10))) SELECT * FROM t",
            "ERROR: A recursive reference from inside an expression subquery is not allowed \
                 [at 1:83]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t ORDER BY n) UNION DISTINCT SELECT 1)) \
                 SELECT * FROM t",
            "ERROR: A subquery containing a recursive reference must not use INTERSECT, UNION, \
                 or EXCEPT with the DISTINCT modifier [at 1:90]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t LIMIT 10) UNION DISTINCT SELECT 1)) \
                 SELECT * FROM t",
            "ERROR: A subquery containing a recursive reference must not use INTERSECT, UNION, \
                 or EXCEPT with the DISTINCT modifier [at 1:90]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n FROM \
                 (SELECT n FROM (SELECT n FROM t ORDER BY n) LIMIT 10)) SELECT * FROM t",
            "ERROR: A subquery containing a recursive reference must not contain an ORDER BY \
                 clause [at 1:90]",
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
    assert_service_replies(&[
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ONLY_UNION_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 3) \
             SELECT * FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT 2) SELECT * FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "WITH RECURSIVE t AS ((SELECT 1 AS n UNION DISTINCT SELECT 2) \
             UNION ALL SELECT n + 1 FROM t WHERE n < 3) SELECT * FROM t",
            ACCEPTED_OUTRIGHT,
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
            ACCEPTED_OUTRIGHT,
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
