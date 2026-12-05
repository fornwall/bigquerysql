use super::{
    ACCEPTED_OUTRIGHT, assert_upstream_replies_with_evidence, assert_well_formed, catalog, err,
};
use bigquerysql::analyze;

#[test]
fn with_recursive_owns_upstreams_rejections() {
    assert_eq!(
        err(
            "WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT a + 1 FROM q) \
             WITH DEPTH AS d BETWEEN 1 AND 3 SELECT * FROM q"
        )
        .upstream_string(),
        "ERROR: Recursion depth modifier is not supported [at 1:67]",
        "naming the depth column and bounding it does not buy the modifier a BigQuery \
         feature, so the resolved tree has no recursion depth modifier",
    );
}

#[test]
fn one_enclosure_answers_for_a_recursive_reference_nested_inside_two_of_them() {
    assert_upstream_replies_with_evidence(
        &[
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
        ],
        "the enclosure ranked first in set_op.rs's IN_REFUSAL_PRIORITY answers, not the one \
         the walk reached first; each reply here is what the live service said on 2026-08-03. \
         Both pairs adjacent in that table are here, which is every adjacent pair the service \
         can adjudicate: NestedWithEntry over SubqueryExpr, and OrderBy over Limit",
    );
}

#[test]
fn a_recursive_union_distinct_is_refused_in_the_services_own_words() {
    const ONLY_UNION_ALL: &str = "Only UNION ALL is supported for WITH RECURSIVE.";
    const NESTED: &str = "WITH RECURSIVE is only allowed at the top level of the SELECT, \
        CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.";
    for (sql, reply) in [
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
    ] {
        let got = match analyze(sql, &catalog()) {
            Ok(analysis) => {
                assert_well_formed(sql, analysis.statement());
                ACCEPTED_OUTRIGHT.to_string()
            }
            Err(error) => error.bigquery_string(),
        };
        assert_eq!(
            got, reply,
            "GoogleSQL resolves a recursive UNION DISTINCT and real BigQuery refuses it with a \
             sentence carrying no `at [L:C]` position, which is what puts the rule in \
             product/post_resolver/with_recursive.rs rather than in analyzer/. Every row is a dry \
             run on bigquerytest-503519, 2026-08-07. The rows that are not the plain refusal are \
             what bound it: a term that never references itself and a UNION DISTINCT nested inside \
             the seed build no RecursiveScan and are accepted; a stored view body is exempt where \
             a CTAS is not; the nesting sentence outranks this one; and this rule outranks the \
             TABLESAMPLE, SAFE-aggregate and null-order rules that sit later in `validate`\nfor \
             `{sql}`",
        );
    }
}
