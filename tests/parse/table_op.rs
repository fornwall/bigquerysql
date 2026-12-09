use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_table_operator_the_parser_accepts() {
    assert_parses(&[
        "SELECT * FROM Users TABLESAMPLE RESERVOIR (1 ROWS) WITH WEIGHT REPEATABLE(1)",
        "SELECT * FROM Users TABLESAMPLE RESERVOIR (1 ROWS) WITH WEIGHT REPEATABLE",
        "SELECT * FROM Users TABLESAMPLE BERNOULLI (1 PERCENT) WITH WEIGHT",
        "select a FROM b TABLESAMPLE SYSTEM (1 ROWS) TABLESAMPLE SYSTEM (2 ROWS)",
        "select uId from Users TABLESAMPLE RESERVOIR (cast(@p as int32) ROWS) REPEATABLE(cast(1 as int64))",
        "SELECT * FROM t PIVOT",
        "SELECT * FROM t UNPIVOT",
        "SELECT PIVOT.x FROM t PIVOT",
        "SELECT * FROM t AS x PIVOT(sum(a) FOR b IN (1))",
        "SELECT * FROM t UNPIVOT INCLUDE NULLS (a FOR b IN (c))",
        "select uId from Users TABLESAMPLE RESERVOIR (cast(100 as int64 FORMAT 'x') ROWS)",
        "delete from T where true assert_rows_modified cast(1 as int64 FORMAT 'x')",
        "SELECT * FROM t PIVOT(SUM(x) FOR (y IN (1, 2)) IN (TRUE, FALSE))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y + 1 IN (1, 2))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y IN UNNEST(z) IN (1))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y NOT IN UNNEST(z) IN (1))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y NOT IN (1) IN (2))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y IN @{k=1} (SELECT 1) IN (1))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y IN {MATCH (n) RETURN n} IN (1))",
        "SELECT * FROM t PIVOT(SUM(x) FOR y IS NULL IN (1, 2))",
        "SELECT * FROM t FOR SYSTEM TIME AS OF '2018-01-01'",
        "SELECT * FROM t FOR SYSTEM_TIME AS OF '2018-01-01'",
        "SELECT * FROM t PIVOT(sum(x) FOR `update` IN (1))",
        "SELECT * FROM t UNPIVOT(a FOR `update` IN (b))",
        "SELECT * FROM t UNPIVOT((a, **cols) FOR q IN (b))",
    ]);
    assert_parse_errors(&[
        (
            "select uId from Users RESERVOIR TABLESAMPLE (100 ROWS)",
            "Syntax error: Unexpected \"(\" at [1:45]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR ROWS(100)",
            "Syntax error: Expected \"(\" but got keyword ROWS at [1:45]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (100)",
            "Syntax error: Expected keyword PERCENT or keyword ROWS but got \")\" at [1:49]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (100 ROW)",
            "Syntax error: Expected keyword PERCENT or keyword ROWS but got keyword ROW at [1:50]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (safe_cast(100 as int32) ROWS)",
            "Syntax error: Unexpected keyword SAFE_CAST at [1:46]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (cast(col as int32) ROWS)",
            "Syntax error: Expected \"@\" or \"@@\" or integer literal but got identifier \"col\" \
             at [1:51]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (cast(1.0 as int32) ROWS)",
            "Syntax error: Expected \"@\" or \"@@\" or integer literal but got floating point \
             literal \"1.0\" at [1:51]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (col ROWS)",
            "Syntax error: Unexpected identifier \"col\" at [1:46]",
        ),
        (
            "select uId from Users TABLESAMPLE RESERVOIR (100 ROWS) REPEATABLE(cast(col as int64))",
            "Syntax error: Expected \"@\" or \"@@\" or integer literal but got identifier \"col\" \
             at [1:72]",
        ),
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR y IS NULL IN (1) IN (2))",
            "Syntax error: Expected \")\" but got keyword IN at [1:51]",
        ),
    ]);
}

#[test]
fn every_table_operator_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "SELECT * FROM t PIVOT(SUM(x) FOR y IN (1, 2) IN (TRUE, FALSE))",
            "Syntax error: Expected \")\" but got keyword IN at [1:46]",
        ),
        (
            "SELECT * FROM t UNPIVOT(**cols FOR q IN (a))",
            "Syntax error: Unexpected \"**\" at [1:25]",
        ),
    ]);
}
