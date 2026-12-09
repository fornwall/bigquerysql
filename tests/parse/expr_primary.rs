use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_primary_expression_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "select INTERVAL 1",
            "Syntax error: Unexpected end of statement at [1:18]",
        ),
        (
            "select INTERVAL 1 YEAR TO",
            "Syntax error: Unexpected end of statement at [1:26]",
        ),
        ("select a[]", "Syntax error: Unexpected \"]\" at [1:10]"),
        (
            "select a[0",
            "Syntax error: Expected \"]\" but got end of statement at [1:11]",
        ),
        ("select a[0 + ]", "Syntax error: Unexpected \"]\" at [1:14]"),
        (
            "select case end",
            "Syntax error: Unexpected keyword END at [1:13]",
        ),
        (
            "select case a end",
            "Syntax error: Expected keyword WHEN but got keyword END at [1:15]",
        ),
        (
            "select case when a then 1",
            "Syntax error: Expected keyword ELSE or keyword END but got end of statement at [1:26]",
        ),
        (
            "select case when a then end",
            "Syntax error: Unexpected keyword END at [1:25]",
        ),
        (
            "select case a when 1 then 2",
            "Syntax error: Expected keyword ELSE or keyword END but got end of statement at [1:28]",
        ),
        (
            "select cast(1 as date format)",
            "Syntax error: Unexpected \")\" at [1:29]",
        ),
        (
            "select cast(1 as date format f g)",
            "Syntax error: Expected \")\" but got identifier \"g\" at [1:32]",
        ),
        (
            "select cast(1 as date format f at)",
            "Syntax error: Expected keyword TIME but got \")\" at [1:34]",
        ),
        (
            "select cast(1 as date format f at time)",
            "Syntax error: Expected keyword ZONE but got \")\" at [1:39]",
        ),
        (
            "select cast(1 as date format f at time zone)",
            "Syntax error: Unexpected \")\" at [1:44]",
        ),
        (
            "select cast(1 as date at time zone 'UTC')",
            "Syntax error: Expected \")\" or keyword FORMAT but got keyword AT at [1:23]",
        ),
        (
            "SELECT EXTRACT(x)",
            "Syntax error: Unexpected \")\" at [1:17]",
        ),
        (
            "SELECT EXTRACT(FROM x)",
            "Syntax error: Unexpected keyword FROM at [1:16]",
        ),
        (
            "SELECT EXTRACT(YEAR FROM x AT FOO)",
            "Syntax error: Expected keyword TIME but got identifier \"FOO\" at [1:31]",
        ),
        (
            "SELECT EXTRACT(YEAR FROM x AT TIME FOO)",
            "Syntax error: Expected keyword ZONE but got identifier \"FOO\" at [1:36]",
        ),
        (
            "SELECT EXTRACT(YEAR FROM x AT)",
            "Syntax error: Expected keyword TIME but got \")\" at [1:30]",
        ),
        (
            "SELECT extract FROM t",
            "Syntax error: Expected \"(\" but got keyword FROM at [1:16]",
        ),
        (
            "SELECT -NOT a",
            "Syntax error: Unexpected keyword NOT at [1:9]",
        ),
        ("SELECT **a.*", "Syntax error: Unexpected \"*\" at [1:12]"),
        ("SELECT **a.b.*", "Syntax error: Unexpected \"*\" at [1:14]"),
        (
            "SELECT * * a",
            "Syntax error: Expected end of input but got \"*\" at [1:10]",
        ),
        (
            "SELECT * a",
            "Syntax error: Expected end of input but got identifier \"a\" at [1:10]",
        ),
        ("SELECT a.**b", "Syntax error: Unexpected \"**\" at [1:10]"),
    ]);
}

#[test]
fn every_primary_expression_the_parser_accepts() {
    assert_parses(&[
        "select ((a).(b.c)).d",
        "select (1).(x), (1.).(x)",
        "select (a+b).(c.d)",
        "select -a.(b)",
        "select **a.(b)",
        "select a.(b) is null",
        "select count(a.(b))",
        "select a.(b) as x from t",
        "select 1 from t where a.(b)",
        "select 1 from t group by a.(b)",
        "select a.(b).*",
        "select a.(`b c`)",
        "select a[0].f(1)",
        "select (x).(func)(y)",
        "select a.(b.c)(2)",
        "select f(1).g().h(2,3)",
        "select \"abc\".count(distinct *)",
        "select true.f(x clamped between 0 and 2)",
        "select true.f(clamped between 0 and 2)",
        "select (x).f() @{a=1}",
        "select (x).f() over (partition by y)",
        "select (1).b(2)",
        "select (1).(x)(2)",
        "select \"abc\".LEFT",
        "select \"abc\".if, \"abc\".grouping, \"abc\".right, \"abc\".collate, \"abc\".range",
        "select \"abc\".if()",
        "select a[0] from t",
        "select a[0].b from t",
        "select cast(x as array<int64>)",
        "select cast(x as struct<int64>)",
        "select cast(x as range<date>)",
        "select cast(x as map<string, int64>)",
        "select cast(x as function<int64->int64>)",
        "select cast(x as string(10))",
        "select cast(x as numeric(10, 2))",
        "select cast(x as string collate 'und:ci')",
        "select cast(x as interval)",
        "select cast(x as int64 format 'x')",
        "select safe_cast(x as int64 format 'x')",
        "select cast(x as date format f at time zone 'UTC')",
        "select safe_cast(x as date format f at time zone tz)",
        "select cast(x as date FORMAT format)",
        "select cast(cast(x as string format f) as date format g)",
        "select cast((select key) as int64)",
        "select safe_cast",
        "select safe_cast AS x",
        "select cast(x as struct<>)",
        "select cast(1 as int64)<>2",
        "select new a.b.c.d(5)",
        "select new a.b(1 as x, y as z)",
        "select new x {a: 1}",
        "SELECT WITH (a AS 1, a)",
        "SELECT WITH (a AS 1, 2)",
        "SELECT WITH (a AS 1, b AS 2, a+b)",
        "SELECT WITH (`a` AS 1, a)",
        "SELECT WITH (a AS (SELECT 1), a)",
        "SELECT WITH (a AS 1, a) + 1",
        "SELECT f(WITH (a AS 1, a))",
        "SELECT 1 FROM t WHERE WITH (a AS 1, a)",
        "SELECT WITH (a AS WITH (b AS 2, b), a)",
        "SELECT WITH(y AS 5, y).x()",
        "SELECT WITH(a AS [1], a)[OFFSET(0)]",
        "SELECT WITH(a AS 1, a).b",
    ]);
    assert_parse_errors(&[
        (
            "select \"abc\".from",
            "Syntax error: Unexpected keyword FROM at [1:14]",
        ),
        (
            "select safe_cast(1)",
            "Syntax error: Expected keyword AS but got \")\" at [1:19]",
        ),
        (
            "select cast(1 as)",
            "Syntax error: Unexpected \")\" at [1:17]",
        ),
        (
            "select cast(1 int64)",
            "Syntax error: Expected keyword AS but got identifier \"int64\" at [1:15]",
        ),
        (
            "select cast(select 1 as int64)",
            "The argument to CAST is an expression, not a query; to use a query as an expression, \
             the query must be wrapped with additional parentheses to make it a scalar subquery \
             expression at [1:13]",
        ),
        (
            "select cast(x as array<int64>>2)",
            "Syntax error: Expected \")\" or keyword FORMAT but got \">\" at [1:30]",
        ),
    ]);
}
