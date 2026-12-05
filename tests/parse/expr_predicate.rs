use crate::support::{assert_parse_error_messages, assert_parse_errors, assert_parses};
use bigquerysql::parse;

#[test]
fn every_predicate_the_parser_refuses() {
    assert_parse_errors(&[
        "SELECT 1 IS NOT NOT NULL",
        "select x BETWEEN a AND b BETWEEN c AND d",
        "select col BETWEEN a AND b IS NULL",
        "select x BETWEEN a AND b = c",
        "select a IN ()",
        "select a IN (x) IN (y)",
        "select a IN (x) = b",
        "select col BETWEEN a AND b IN (x)",
        "select a LIKE b LIKE c",
        "select a LIKE b IS NULL",
        "select a LIKE NOT b",
        "select col BETWEEN a AND b LIKE c",
        "select a = b = c",
        "select a < b < c",
        "select a = b LIKE c",
        "select a LIKE b = c",
        "select a = b IS NULL",
        "select a IS NULL = b",
        "select a = b IN (x)",
        "select a = b BETWEEN c AND d",
        "select a < b = c",
    ]);
    assert_parses(&[
        "select (col BETWEEN a AND b) IS NULL",
        "select (a IN (x)) = b",
        "select val = any ((select 1) UNION ALL (select 2))",
        "select NOT a LIKE b",
        "select a LIKE b AND c LIKE d",
        "select (a LIKE b) IS NULL",
        "select a LIKE (NOT b)",
        "select (a = b) = c",
        "select (a = b) LIKE c",
        "select (a < b) < c",
        "select (a IS NULL) = b",
        "select a = (b = c)",
        "select a + b = c",
        "select a + b = c + d",
        "select a = b AND c = d",
        "select a = b OR c = d",
    ]);
}

#[test]
fn every_predicate_the_parser_accepts() {
    assert_parses(&[
        "SELECT x IS unknown",
        "SELECT x IS NOT unknown",
        "SELECT x IS UNKNOWN IS NOT UNKNOWN",
        "SELECT x IS UNKNOWN IS NULL",
        "SELECT x IS UNKNOWN = 1",
        "SELECT x IS UNKNOWN BETWEEN 1 AND 2",
        "SELECT x IS UNKNOWN IN (1)",
        "SELECT x IS UNKNOWN LIKE 'a'",
        "SELECT x IS UNKNOWN IS DISTINCT FROM y",
        "SELECT 1 IS LABELED %",
        "SELECT 1 IS LABELED !a",
        "SELECT 1 IS LABELED (a | b)",
        "SELECT source, destination, labeled FROM t",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n IS LABELED) COLUMNS (n IS LABELED Student AS s))",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n IS LABELED | LABELED) COLUMNS (1 AS one))",
        "SELECT a IS LABELED b IS LABELED c",
        "SELECT (a IS SOURCE OF e) IS DESTINATION OF d",
        "SELECT n IS LABELED a[0]",
        "SELECT n IS LABELED a.f()",
        "SELECT n IS LABELED a {x: 1}",
        "SELECT n IS LABELED a.b.c[1].d",
        "SELECT n IS LABELED a.b = 1",
        "SELECT n IS LABELED a.b IS LABELED c",
        "SELECT n IS LABELED a = 1",
        "SELECT n IS LABELED a IS NULL",
        "SELECT n IS LABELED a BETWEEN 1 AND 2",
        "SELECT n IS LABELED a IN (1, 2)",
        "SELECT n IS LABELED a IS SOURCE OF e",
        "SELECT n IS LABELED a.*",
        "SELECT a IS DISTINCT FROM b + c",
        "select a IN (select x from t)",
        "SELECT 1 IN { MATCH (a) RETURN a }",
        "SELECT 1 IN @{k=1} (SELECT 1)",
        "SELECT 1 = ANY @{k=1} (SELECT 1)",
        "select x NOT IN UNNEST([])",
        "select x from T where x IN UNNEST( (select 1) )",
        "select x IN UNNEST(x + y, x)",
        "select x IN UNNEST(a, mode => 'pad')",
        "select x IN UNNEST(a, b, mode => e -> e)",
        "select 1 != some (1,2,3)",
        "select 1 < any (1,2,3)",
        "select 1 <= some (1,2,3)",
        "select 1 > all (1,2,3)",
        "select 1 >= any (1,2,3)",
        "select val = any (select x from t)",
        "select 'a' LIKE SOME ('a')",
        "select 'a' LIKE ALL (select 'a')",
        "select 'a' LIKE some UNNEST(['a', 'b'])",
        "select 'a' like all ('a', 'b', 'c') and 'b'",
        "select (a > any (b)) < c",
        "select a IS NOT NULL.b()",
        "select a IS FALSE.b[0]",
        "select a IS NULL.(b.c)",
        "select a IS NULL{}",
        "select a IN (1,2).b",
        "select a NOT IN (1,2).b()",
        "select a IN (select 1).b",
        "select a IN UNNEST(x).b",
        "select a = ANY (1,2).b",
        "select a LIKE ANY (1,2).b",
        "select a LIKE ANY UNNEST(x).b",
        "select a IS NULL.b = 1",
        "select a IS NULL.b IS NULL",
        "select a IS NULL.b BETWEEN 1 AND 2",
        "select a = b .c",
        "select a IS DISTINCT FROM b .c",
        "select a BETWEEN 1 AND 2 .b",
        "select 1 IN ((from t))",
        "select 'a' LIKE ANY (from t)",
        "select 1 = ANY (from t)",
        "select 1 IN ((from t), 2)",
        "SELECT 1 IS NULL IS DISTINCT FROM TRUE",
        "SELECT 1 IS NOT NULL IS DISTINCT FROM TRUE",
        "SELECT 1 IS TRUE IS DISTINCT FROM TRUE",
        "SELECT 1 IS FALSE IS DISTINCT FROM TRUE",
        "SELECT 1 IN (1) IS DISTINCT FROM TRUE",
        "SELECT 1 NOT IN (1) IS DISTINCT FROM TRUE",
        "SELECT 1 IN UNNEST([1]) IS DISTINCT FROM TRUE",
        "SELECT 'a' LIKE ANY ('a') IS DISTINCT FROM TRUE",
        "SELECT 'a' LIKE SOME ('a') IS DISTINCT FROM TRUE",
        "SELECT 'a' LIKE ALL ('a') IS DISTINCT FROM TRUE",
        "SELECT 'a' NOT LIKE ANY ('a') IS DISTINCT FROM TRUE",
        "SELECT 'a' LIKE ANY UNNEST(['a']) IS DISTINCT FROM TRUE",
        "SELECT 1 IS NULL IS NOT DISTINCT FROM TRUE",
        "SELECT 1 IN (1) IS NOT DISTINCT FROM TRUE",
        "select 1 IN (((select 1)))",
        "select 1 IN ((((((select 1))))))",
        "select 1 NOT IN (((select 1)))",
        "select 1 IN @{k=1} ((((((select 1))))))",
        "select 1 NOT IN @{k=1} (((select 1)))",
        "select val = any (((select 1)))",
        "select val <= some (((select 1)))",
        "select 'a' LIKE ANY ((('b')))",
        "select 'a' NOT LIKE ALL (((select 'b')))",
        "select 1 IN (((from t)))",
        "select 1 IN (((with a as (select 1) select * from a)))",
        "select 1 IN (((select 1) limit 3))",
        "select 1 IN (((select 1) order by 1))",
        "select 1 IN ((((select 1)) union all (select 2)))",
        "select 1 IN (((select 1)), 2)",
        "select 1 IN (((1)))",
        "select 1 IN ((((select 1) + 2)))",
        "select 1 IN @{k=1} (((select 1) UNION ALL (select 2)))",
        "select val = any (((select 1) UNION ALL (select 2)))",
        "select 1 IN ((((select 1) INTERSECT DISTINCT (select 2))))",
        "select 1 IN (((TABLE t)))",
        "select 1 IN @{k=1} (TABLE t)",
        "select 1 IN @1 (TABLE t)",
        "select val = any (TABLE t)",
        "select 'a' LIKE ANY (TABLE t)",
    ]);
}

#[test]
fn an_unparenthesized_middle_operand_is_reported_at_its_start() {
    for middle in [
        "a = b",
        "a < b",
        "a > b",
        "a <= b",
        "a >= b",
        "a <> b",
        "a !=b",
        "a OR b",
        "a LIKE b",
        "a IN (b)",
        "a IS FALSE",
        "a BETWEEN b AND b",
    ] {
        assert_parse_error_messages(&[(
            &format!("select x BETWEEN {middle} AND c"),
            "ERROR: Syntax error: Expression in BETWEEN must be parenthesized [at 1:18]",
        )]);
    }
    assert_parses(&[
        "select x BETWEEN a << b AND c",
        "select x BETWEEN a >> b AND c",
        "select x BETWEEN a & b AND c",
        "select x BETWEEN a ^ b AND c",
        "select x BETWEEN a | b AND c | d",
        "select x BETWEEN a AND b AND c",
        "select x BETWEEN (a BETWEEN b AND c) AND d",
    ]);
}

#[test]
fn a_not_distinct_without_its_is_is_shifted_and_then_rejected() {
    const EXPECTED_AT_14: &str = "ERROR: Syntax error: Expected keyword BETWEEN or keyword IN \
                                  or keyword LIKE but got keyword DISTINCT [at 1:14]";
    #[rustfmt::skip]
    assert_parse_error_messages(&[
        ("SELECT a NOT DISTINCT FROM b", EXPECTED_AT_14),
        ("SELECT a NOT DISTINCT", EXPECTED_AT_14),
        ("SELECT a NOT DISTINCT b", EXPECTED_AT_14),
        ("SELECT a NOT distinct FROM b", EXPECTED_AT_14),
        ("SELECT a NOT DISTINCT FROM b AND c", EXPECTED_AT_14),
        (
            "SELECT a IS NULL NOT DISTINCT FROM c",
            "ERROR: Syntax error: Expected keyword BETWEEN or keyword IN or keyword LIKE but got \
             keyword DISTINCT [at 1:22]",
        ),
        (
            "SELECT (a = b) NOT DISTINCT FROM c",
            "ERROR: Syntax error: Expected keyword BETWEEN or keyword IN or keyword LIKE but got \
             keyword DISTINCT [at 1:20]",
        ),
        (
            "SELECT a = b NOT DISTINCT FROM c",
            "ERROR: Syntax error: Unexpected keyword NOT [at 1:14]",
        ),
        (
            "SELECT a LIKE 'x' NOT DISTINCT FROM c",
            "ERROR: Syntax error: Unexpected keyword NOT [at 1:19]",
        ),
        (
            "SELECT a BETWEEN 1 AND 2 NOT DISTINCT FROM c",
            "ERROR: Syntax error: Unexpected keyword NOT [at 1:26]",
        ),
        ("SELECT NOT DISTINCT FROM b", "ERROR: Syntax error: Unexpected keyword NOT [at 1:8]"),
        ("SELECT NOT IN (1)", "ERROR: Syntax error: Unexpected keyword NOT [at 1:8]"),
        ("SELECT NOT LIKE 'x'", "ERROR: Syntax error: Unexpected keyword NOT [at 1:8]"),
        ("SELECT NOT BETWEEN 1 AND 2", "ERROR: Syntax error: Unexpected keyword NOT [at 1:8]"),
        ("SELECT a + NOT IN (1)", "ERROR: Syntax error: Unexpected keyword NOT [at 1:12]"),
        ("SELECT NOT NOT DISTINCT", "ERROR: Syntax error: Unexpected keyword NOT [at 1:12]"),
    ]);
    assert_parses(&[
        "SELECT NOT a",
        "SELECT NOT NOT a",
        "SELECT NOT a IN (1)",
        "SELECT a NOT IN (1)",
        "SELECT a NOT LIKE 'x'",
        "SELECT a NOT BETWEEN 1 AND 2",
        "CREATE TABLE t (a INT64, FOREIGN KEY (a) REFERENCES u (b) MATCH NOT DISTINCT)",
    ]);
}

const GRAPH_IS_ARMS: [&str; 6] = [
    "IS SOURCE OF e",
    "IS NOT SOURCE OF e",
    "IS DESTINATION OF e",
    "IS NOT DESTINATION OF e",
    "IS LABELED M",
    "IS NOT LABELED M",
];

#[test]
fn the_graph_predicates_take_a_closed_left_operand_because_their_arms_carry_no_gate() {
    for (sql, service_reply) in [
        (
            "SELECT 1 IS NULL IS SOURCE OF 2",
            "No matching signature for operator IS SOURCE OF / Argument types: BOOL, INT64 \
             / Signature: GRAPH_NODE IS SOURCE OF GRAPH_EDGE at [1:8]",
        ),
        (
            "SELECT 1 IS NULL IS NOT DESTINATION OF 2",
            "No matching signature for operator IS DESTINATION OF / Argument types: BOOL, \
             INT64 at [1:8]",
        ),
        (
            "SELECT 1 IS NULL IS LABELED M",
            "Operand to IS LABELED must be a graph element at [1:8]",
        ),
        (
            "SELECT 1 IS NULL IS NOT LABELED M",
            "Operand to IS LABELED must be a graph element at [1:8]",
        ),
        (
            "SELECT 1 IN (2) IS LABELED M",
            "Operand to IS LABELED must be a graph element at [1:8]",
        ),
    ] {
        assert!(
            parse(sql).is_ok(),
            "`{sql}` must parse: a dry run against bigquerytest-503519 on 2026-08-01 answered \
             `{service_reply}`, which is the resolver speaking, so the service's parser accepted \
             it"
        );
    }

    for lhs in [
        "1 IS NULL",
        "1 IS NOT NULL",
        "1 IS TRUE",
        "1 IS FALSE",
        "1 IN (2)",
        "1 NOT IN (2)",
        "1 IN UNNEST([2])",
        "1 IN (SELECT 1)",
        "1 = ANY (2, 3)",
        "'a' LIKE ANY ('b', 'c')",
        "1 IS UNKNOWN",
        "1 IS LABELED M",
    ] {
        for arm in GRAPH_IS_ARMS {
            let sql = format!("SELECT {lhs} {arm}");
            assert!(
                parse(&sql).is_ok(),
                "`{sql}` must parse: googlesql.tm's graph_expression arms carry no \
                 IsAllowedInComparison check, so the gate is_operator's null, boolean and \
                 UNKNOWN arms carry does not reach them"
            );
        }
    }

    for lhs in [
        "1 = 2",
        "1 LIKE '2'",
        "1 BETWEEN 2 AND 3",
        "1 IS DISTINCT FROM 2",
        "1 IS SOURCE OF e",
    ] {
        for arm in GRAPH_IS_ARMS {
            let sql = format!("SELECT {lhs} {arm}");
            let at = lhs.len() + 9;
            let err = parse(&sql).expect_err("an open left operand stays refused");
            assert_eq!(
                err.upstream_string(),
                format!("ERROR: Syntax error: Unexpected keyword IS [at 1:{at}]"),
                "`{sql}`: an open left operand puts the %nonassoc lookahead ahead of the graph \
                 rule's reduce, and no gate of ours may take that error's place"
            );
        }
    }
}
