use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_constructor_the_parser_accepts() {
    assert_parses(&[
        "select ARRAY(select 1)",
        "select ARRAY<ARRAY<int64>>[[1]]",
        "select ARRAY<int64 collate 'und:ci'>[1]",
        "select STRUCT {a: 1}",
        "select STRUCT {}",
        "select STRUCT<int32>{}",
        "select struct<f int32, y string>(x, y as def, 77)",
        "select struct<int32, int32>(1,2)",
        "select EXISTS((select 1))",
        "select ARRAY((select 1))",
        "select (1)",
        "select (1, 2)",
        "select (select 1)",
        "SELECT EXISTS(SELECT 1)",
        "SELECT EXISTS @{a=1} (SELECT 1)",
        "SELECT EXISTS @1 (SELECT 1)",
        "SELECT ARRAY(SELECT 1)",
        "SELECT ARRAY[1], ARRAY<INT64>[1], ARRAY<INT64>[]",
        "SELECT CAST([1] AS ARRAY<INT64>)",
        "SELECT `exists`, `array`",
        "DROP TABLE IF EXISTS t",
        "CREATE TABLE IF NOT EXISTS t (a ARRAY<INT64>)",
        "select (((select 1)) union all (select 2))",
        "select 1 IN ( ( (select 1) UNION ALL (select 2) ), (select 3) )",
        "select ((select 1) + 2)",
        "select ((1))",
        "select ( ((select 1) union all (select 2)), (select 3) )",
        "select ( ((select 1) limit 3), (select 3) )",
        "select ((select 1) order by 1)",
        "select ((select 1) |> where true)",
        "select ((select 1) |> insert into t)",
        "select (((select 1) AS x))",
        "select ((((select 1) AS x) AS y))",
        "select (((((select 1) AS x) AS y) AS z))",
        "select ((select 1) AS x) + 1",
        "select (((select 1) AS x), 2)",
        "select ((with a as (select 1) select * from a) AS x)",
        "select ((from t) AS x)",
        "select ((table t) AS x)",
        "select (((select 1) AS x) union all ((select 2) AS y))",
        "select ((select 1) AS x order by 1)",
        "select ((select 1) AS x |> where true)",
        "select (((select 1) union all (select 2)) AS x)",
        "select ((select 1) AS `x`)",
        "SELECT 1 IN ((SELECT 1) AS x)",
        "SELECT 1 NOT IN ((SELECT 1) AS x)",
        "SELECT 1 IN ((((SELECT 1) AS x)))",
        "SELECT 1 IN @{k=1} ((SELECT 1) AS x)",
        "SELECT 1 IN ((TABLE t) AS x)",
        "SELECT 1 = ANY ((SELECT 1) AS x)",
        "SELECT 1 LIKE ANY @{k=1} ((SELECT 1) AS x)",
        "FROM t |> EXTEND ((SELECT 1) AS x)",
        "DELETE FROM t THEN RETURN WITH ACTION ((TABLE t) AS x)",
        "SELECT (TABLE t)",
        "SELECT (TABLE t WHERE x)",
        "SELECT 1 FROM t |> EXTEND (TABLE t)",
        "SELECT 1 FROM t |> AGGREGATE (TABLE t) + COUNT(*)",
        "DELETE FROM t THEN RETURN WITH ACTION (TABLE t)",
        "SELECT EXISTS(TABLE t)",
        "SELECT ARRAY(TABLE t)",
        "SELECT EXISTS(TABLE t.u)",
        "SELECT EXISTS(TABLE t WHERE x)",
        "SELECT EXISTS((TABLE t))",
        "SELECT EXISTS @{a=1} (TABLE t)",
    ]);
    assert_parse_errors(&[
        ("select [][]", "Syntax error: Unexpected \"]\" at [1:11]"),
        ("select [1, 2,]", "Syntax error: Unexpected \"]\" at [1:14]"),
        (
            "select ARRAY",
            "Syntax error: Expected \"(\" or \"<\" or \"[\" or \"{\" but got end of statement at \
             [1:13]",
        ),
        ("select ()", "Syntax error: Unexpected \")\" at [1:9]"),
        ("select (1, 2,)", "Syntax error: Unexpected \")\" at [1:14]"),
        (
            "select STRUCT(1 b)",
            "Syntax error: Expected \")\" or \",\" but got identifier \"b\" at [1:17]",
        ),
        (
            "select ((select 1) offset 1)",
            "Syntax error: Expected \",\" but got keyword OFFSET at [1:20]",
        ),
    ]);
}

#[test]
fn every_constructor_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "select EXISTS(1)",
            "Syntax error: Unexpected integer literal \"1\" at [1:15]",
        ),
        (
            "select ARRAY(1+2)",
            "Syntax error: Unexpected integer literal \"1\" at [1:14]",
        ),
    ]);
}
