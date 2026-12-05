use crate::support::assert_parses;

#[test]
fn every_braced_expression_the_parser_accepts() {
    assert_parses(&[
        "SELECT {}",
        "SELECT {bar:3,}",
        "SELECT {a: 1, (b) {c: 2}}",
        "SELECT {a:1 b:2, c:3}",
        "SELECT {1: 2}, {a AND b: 1}, {a[0]: 1}, {a.(b): 1}",
        "SELECT {a *: 1, b ?: 2, c: 3}",
        "SELECT {a * : 1}",
        "SELECT {a:1}.b, {a:1}[0]",
        "SELECT 1 {a:1}, COUNT(*) {a:1}, COUNT(*) OVER () {a:1}",
        "SELECT * FROM t WHERE {a:1}",
        "SELECT NEW package.Message { field: FORK() }",
        "select new interval {a: 1}",
        "select new x()",
        "select 1 + new `x y`().field",
        "SELECT VALUE @{a=1} { RETURN 1 }",
        "SELECT VALUE { RETURN 1 }",
        "SELECT value",
        "SELECT value.a, value[0], value + 1 FROM t",
        "SELECT 1 AS value, 2 value",
        "SELECT value(1)",
        "SELECT AS VALUE STRUCT(1 AS a)",
        "SELECT * FROM value AS value",
        "SELECT {VALUE { MATCH (a) RETURN a }: 1}",
        "SELECT {VALUE { MATCH (a) RETURN a }.foo {x: 1}}",
        "SELECT {VALUE { MATCH (a) RETURN a } AND b: 1}",
        "SELECT {VALUE {}}",
        "SELECT {VALUE {a: 1}}",
        "SELECT {VALUE {a: 1} }",
        "SELECT {a:1 VALUE {b: 2}}",
        "SELECT {VALUE @{a=1} { MATCH (a) RETURN a }: 1}",
    ]);
}
