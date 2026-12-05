use crate::support::{assert_parse_errors, assert_parses, assert_unsupported};
use bigquerysql::parse;

#[test]
fn every_function_call_the_parser_accepts() {
    assert_parses(&[
        "SELECT * FROM t",
        "SELECT f()",
        "SELECT f(a, 1)",
        "SELECT 1 -- trailing\n;",
        "SELECT /* c */ 1",
        "select replace_fields(some_proto, 0 AS nested.int32_field)",
        "select replace_fields(some_proto, 0 as repeated_field[offset(0)])",
        "select replace_fields(some_proto, 0 AS nested.(extension_field))",
        "select replace_fields(p, 1 as a, 2 as b)",
        "select replace_fields(replace_fields(q, 1 AS a), 2 AS b)",
        "select sum(sequence `clamped`)",
        "select sum(sequence clampedx)",
        "select SUM(having max 1) as a from T",
        "select sort_count(order by Key) as c from T",
        "select array_agg(limit 5) as a from T",
        "select sum(ignore nulls) from T",
        "select anon_count(WITH REPORT) from t",
        "select sum(where x > 1) from T",
        "select grouping(x), left(s, 2), right(s, 2), collate(x), range(x)",
        "select * from a LEFT JOIN b ON x",
        "select 1 from a LEFT JOIN b ON true LEFT JOIN c ON true",
        "from a |> LEFT JOIN b ON true",
        "select * from t order by x collate 'und:ci' desc, y",
        "select a from t group by grouping sets (a, b)",
        "select a from t group by rollup(a), cube(b)",
        "from t |> aggregate count(*) group by grouping sets (a), b",
        "select a, RANGE<DATE>'[2020-01-01, 2020-02-01)', b from t",
        "select if(x, 1, 2), left(s, 1), right(s, 1), grouping(g) from t group by g",
        "select sum(x) over (order by a, b range between unbounded preceding \
         and current row) from t",
        "from t |> select a,",
        "from t |> order by a,",
        "from t |> aggregate count(*) group by a,",
        "select FILTER([1,2,3], e -> e > 1)",
        "select FILTER([1,2,3], (e, i) -> e > i)",
        "select Func([1,2,3], a.b.c -> e > 1)",
        "select Func([1,2,3], (e, i>0) -> e > 1)",
        "select f(1, named_lambda => e -> e)",
        "CALL proc_on_named_lambda(1, named_lambda => e -> e)",
        "select f(a.b.c)",
        "select f((e, i))",
        "select f((e))",
        "select with(x as 1, x)",
        "select f(with(x as 1, x)) from t",
        "select f(with report) from t",
        "select x from T group by all",
        "SELECT f(() -> 1)",
        "SELECT f(x => () -> 1)",
        "select f(MODEL m)",
        "select f(n => COLUMNS(x))",
        "select f(n => e -> e)",
        "select f(model)",
        "select f(function)",
        "select f(sequence)",
        "select sum(model clamped between 1 and 2)",
        "select func(name=>INPUT)",
        "select func(`INPUT`)",
        "SELECT f(CLAMPED)",
        "SELECT f(ALIGN)",
        "SELECT SUM(HAVING MAX 1)",
        "SELECT anon_count(WITH REPORT)",
        "SELECT f(WITH(x AS 1, x))",
        "SELECT ML.PREDICT(MODEL m)",
        "SELECT ML.PREDICT(MODEL m.n)",
        "SELECT ML.PREDICT(MODEL m, 1)",
        "SELECT ML.PREDICT(MODEL m, (SELECT 1))",
        "SELECT ML.PREDICT(MODEL m, STRUCT(1 AS x))",
        "SELECT ML.PREDICT(1, MODEL m)",
        "SELECT f(MODEL m.n.o, MODEL p)",
        "SELECT f(MODEL m) FROM t",
        "SELECT f(MODEL m ORDER BY x)",
        "SELECT f(MODEL m) OVER ()",
        "SELECT f(bar(MODEL m))",
        "SELECT (1).f(MODEL m)",
        "SELECT f(MODEL m) + 1",
        "SELECT f(MODEL)",
        "SELECT f(SEQUENCE)",
    ]);
    assert_parse_errors(&["select f(with(1))", "select f(with x)"]);
}

#[test]
fn every_function_call_the_parser_refuses() {
    assert_parse_errors(&[
        "SELECT f(a, *)",
        "SELECT f(*, *)",
        "select replace_fields()",
        "select replace_fields(some_proto)",
        "select replace_fields(some_proto, modified_value)",
        "select replace_fields(some_proto, modified_value as)",
        "select replace_fields(some_proto, as modified_field)",
        "select replace_fields(, 0 as int32_field)",
        "SELECT ARRAY_ZIP(array1 first)",
        "select sum(x group by all) from T",
    ]);
    assert_parses(&["select `replace_fields`(1)"]);
}

#[test]
fn every_function_call_that_is_unported() {
    assert_unsupported(&["SELECT COUNT() WITHIN (RANGE FROM 1 TO 2)"]);
}

#[test]
fn the_scalar_argument_shapes_the_service_rejects_are_rejected_with_its_words() {
    for (sql, refused_by_upstream, reply) in [
        (
            "SELECT foo(TABLE sq_scratch.t)",
            "ERROR: Syntax error: Expected \")\" but got identifier \"sq_scratch\" [at 1:18]",
            "Syntax error: Expected \")\" but got identifier \"sq_scratch\" at [1:18]",
        ),
        (
            "SELECT foo(CONNECTION `us.x`)",
            "ERROR: Syntax error: Expected \")\" but got identifier `us.x` [at 1:23]",
            "Syntax error: Expected \")\" but got identifier `us.x` at [1:23]",
        ),
        (
            "SELECT foo(MODEL 5)",
            "ERROR: Syntax error: Expected \")\" but got integer literal \"5\" [at 1:18]",
            "Syntax error: Expected \")\" but got integer literal \"5\" at [1:18]",
        ),
        (
            "SELECT foo((MODEL sq_scratch.m))",
            "ERROR: Syntax error: Expected \",\" but got identifier \"sq_scratch\" [at 1:19]",
            "Syntax error: Expected \",\" but got identifier \"sq_scratch\" at [1:19]",
        ),
        (
            "SELECT foo(MODEL sq_scratch.m AS x)",
            "ERROR: Syntax error: Expected \")\" but got keyword AS [at 1:31]",
            "Syntax error: Expected \")\" but got keyword AS at [1:31]",
        ),
        (
            "SELECT foo(SEQUENCE sq_scratch.s AS y)",
            "ERROR: Syntax error: Expected \")\" but got keyword AS [at 1:34]",
            "Syntax error: Expected \")\" but got keyword AS at [1:34]",
        ),
    ] {
        let err = parse(sql).expect_err(
            "the service refuses this shape at parse, so accepting it would be a wrong answer",
        );
        assert_eq!(err.upstream_string(), refused_by_upstream, "for `{sql}`");
        assert_eq!(
            err.bigquery_string(),
            reply,
            "the service rejects `{sql}` with this positioned reply: TABLE and CONNECTION path \
             arguments do not exist in scalar call position in BigQuery — the keyword parses as a \
             plain identifier and the path after it is the unexpected token",
        );
    }
}
