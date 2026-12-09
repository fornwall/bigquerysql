use crate::support::{assert_parse_errors, assert_parses, assert_tree};

#[test]
fn every_query_suffix_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "WITH a as select 1 select * from a",
            "Syntax error: Expected \"(\" but got keyword SELECT at [1:11]",
        ),
        (
            "WITH a as (select 1), select * from a",
            "Syntax error: Trailing comma after the WITH clause before the main query is not \
             allowed at [1:23]",
        ),
        (
            "WITH a as (select 1)",
            "Syntax error: Unexpected end of statement at [1:21]",
        ),
        (
            "SELECT 1 LIMIT",
            "Syntax error: Unexpected end of statement at [1:15]",
        ),
        (
            "SELECT 1 LIMIT 1, 2",
            "Syntax error: Expected end of input but got \",\" at [1:17]",
        ),
    ]);
    assert_parses(&["WITH q AS (from t) select * from q"]);
}

#[test]
fn every_query_suffix_the_parser_accepts() {
    assert_parses(&[
        "SELECT x FROM t ORDER BY x DESC NULLS FIRST",
        "SELECT x FROM t ORDER BY 1",
        "SELECT x FROM t ORDER BY a + b",
        "SELECT 1 x ORDER BY 1 |> WHERE 1",
        "SELECT a | b FROM t",
        "SELECT 1 LIMIT 1 + 1",
        "SELECT 1 LIMIT cast(1 as int64) OFFSET 0",
        "(SELECT * FROM t1) AS q1\nUNION ALL\n(SELECT * FROM t2) AS q2",
        "(SELECT * FROM t1) AS q1\nORDER BY x",
        "(SELECT * FROM t1) AS q1\nLIMIT 10",
        "(FROM t1) AS q1\n|> WHERE true",
        "from t |> where true |> select x",
        "select (from t), EXISTS(from t1), ARRAY(from t2) from (from t)",
        "(from t) union all (select 1)",
        "from (select * from t)",
        "from tvf(1,2)",
        "WITH q AS (TABLE t) SELECT 1",
        "WITH q AS (TABLE t.u) SELECT 1",
        "WITH q AS (TABLE t WHERE x) SELECT 1",
        "WITH q AS ((TABLE t)) SELECT 1",
        "CREATE VIEW v AS (TABLE pivot(1))",
        "CREATE VIEW v AS ((TABLE pivot(1)))",
    ]);
    assert_parse_errors(&[
        (
            "SELECT x FROM t ORDER BY x ASC DESC",
            "Syntax error: Expected end of input but got keyword DESC at [1:32]",
        ),
        (
            "SELECT x FROM t ORDER BY x NULLS",
            "Syntax error: Expected keyword FIRST or keyword LAST but got end of statement at \
             [1:33]",
        ),
    ]);
}

const SELECT_X_FROM_T: &str = "    Select [0-15] [SELECT x FROM t]
      SelectList [7-8] [x]
        SelectColumn [7-8] [x]
          PathExpression [7-8] [x]
            Identifier(x) [7-8] [x]
      FromClause [9-15] [FROM t]
        TablePathExpression [14-15] [t]
          PathExpression [14-15] [t]
            Identifier(t) [14-15] [t]";

#[test]
fn an_order_by_and_a_page_clause_dump_as_siblings_of_the_select() {
    for (sql, head, clauses) in [
        (
            "SELECT x FROM t ORDER BY x NULLS LAST",
            "\
QueryStatement [0-37] [SELECT x FROM...NULLS LAST]
  Query [0-37] [SELECT x FROM...NULLS LAST]",
            "    OrderBy [16-37] [ORDER BY x NULLS LAST]
      OrderingExpression(ASC) [25-37] [x NULLS LAST]
        PathExpression [25-26] [x]
          Identifier(x) [25-26] [x]
        NullOrder(NULLS LAST) [27-37] [NULLS LAST]",
        ),
        (
            "SELECT x FROM t LIMIT 10",
            "\
QueryStatement [0-24] [SELECT x FROM t LIMIT 10]
  Query [0-24] [SELECT x FROM t LIMIT 10]",
            "    LimitOffset [16-24] [LIMIT 10]
      Limit [16-24] [LIMIT 10]
        IntLiteral(10) [22-24] [10]",
        ),
        (
            "SELECT x FROM t LIMIT 10 OFFSET 5",
            "\
QueryStatement [0-33] [SELECT x FROM...10 OFFSET 5]
  Query [0-33] [SELECT x FROM...10 OFFSET 5]",
            "    LimitOffset [16-33] [LIMIT 10 OFFSET 5]
      Limit [16-24] [LIMIT 10]
        IntLiteral(10) [22-24] [10]
      IntLiteral(5) [32-33] [5]",
        ),
        (
            "SELECT x FROM t ORDER BY x LIMIT 10",
            "\
QueryStatement [0-35] [SELECT x FROM...x LIMIT 10]
  Query [0-35] [SELECT x FROM...x LIMIT 10]",
            "    OrderBy [16-26] [ORDER BY x]
      OrderingExpression(ASC) [25-26] [x]
        PathExpression [25-26] [x]
          Identifier(x) [25-26] [x]
    LimitOffset [27-35] [LIMIT 10]
      Limit [27-35] [LIMIT 10]
        IntLiteral(10) [33-35] [10]",
        ),
    ] {
        assert_tree(sql, &format!("{head}\n{SELECT_X_FROM_T}\n{clauses}"));
    }
}

#[test]
fn a_system_variable_bound_stops_its_path_at_the_first_component() {
    const CTE: &str = "WITH RECURSIVE t AS (SELECT 1 UNION ALL SELECT 1 FROM t)";
    assert_parses(&[
        &format!("{CTE} WITH DEPTH MAX @@p SELECT 1 FROM t"),
        &format!("{CTE} WITH DEPTH MAX @@ p SELECT 1 FROM t"),
        &format!("{CTE} WITH DEPTH BETWEEN @@p.a AND @@q.5 SELECT 1 FROM t"),
        "SELECT @@p.5",
        "FROM t |> RECURSIVE UNION ALL WITH DEPTH MAX @@p.5 (SELECT 1)",
    ]);
}

#[test]
fn a_dropped_depth_mark_leaves_a_following_table_a_plain_keyword() {
    const CTE: &str = "WITH RECURSIVE t AS (SELECT 1 UNION ALL SELECT 1 FROM t)";
    assert_parses(&[
        &format!("{CTE} WITH DEPTH TABLE t"),
        &format!("{CTE} WITH DEPTH AS d TABLE t"),
        &format!("{CTE} WITH DEPTH MAX 3 TABLE t"),
        &format!("{CTE} WITH DEPTH MAX @@p TABLE t"),
        &format!("{CTE} WITH DEPTH BETWEEN 1 AND UNBOUNDED (TABLE t)"),
        &format!("{CTE} WITH DEPTH BETWEEN @@p.a AND 3 (TABLE t)"),
        &format!("{CTE} WITH DEPTH MAX @@p.a ((TABLE t))"),
        &format!("{CTE} WITH DEPTH MAX @@p.a (SELECT 1 UNION ALL TABLE t)"),
        &format!("{CTE} WITH DEPTH MAX @@p.a SELECT 1"),
    ]);
}
