use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_select_list_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "select all distinct x from t",
            "Syntax error: Unexpected keyword DISTINCT at [1:12]",
        ),
        (
            "select distinct all x from t",
            "Syntax error: Unexpected keyword ALL at [1:17]",
        ),
        (
            "select distinct distinct x from t",
            "Syntax error: Unexpected keyword DISTINCT at [1:17]",
        ),
        (
            "select all all x from t",
            "Syntax error: Unexpected keyword ALL at [1:12]",
        ),
        (
            "select as struct distinct 1",
            "Syntax error: Unexpected keyword DISTINCT at [1:18]",
        ),
        (
            "select * except () from t",
            "Syntax error: Unexpected \")\" at [1:18]",
        ),
        (
            "select a.** from t",
            "Syntax error: Unexpected \"**\" at [1:10]",
        ),
        ("select a.**b", "Syntax error: Unexpected \"**\" at [1:10]"),
        (
            "select a.**[0]",
            "Syntax error: Unexpected \"**\" at [1:10]",
        ),
        (
            "select x.* except()",
            "Syntax error: Unexpected \")\" at [1:19]",
        ),
        (
            "select x.* replace()",
            "Syntax error: Unexpected \")\" at [1:20]",
        ),
        (
            "select x.* replace(a as b) except(c)",
            "Syntax error: Expected end of input but got keyword EXCEPT at [1:28]",
        ),
        (
            "select a.* as astar from t",
            "Syntax error: Expected end of input but got keyword AS at [1:12]",
        ),
        (
            "select a.* astar from t",
            "Syntax error: Expected end of input but got identifier \"astar\" at [1:12]",
        ),
        (
            "select a.*.b",
            "Syntax error: Expected end of input but got \".\" at [1:11]",
        ),
        (
            "select a.*()",
            "Syntax error: Expected end of input but got \"(\" at [1:11]",
        ),
        (
            "select a.* + 1",
            "Syntax error: Expected end of input but got \"+\" at [1:12]",
        ),
        (
            "select a.* *b",
            "Syntax error: Expected end of input but got \"*\" at [1:12]",
        ),
        (
            "from t |> AGGREGATE s.* ASC",
            "Syntax error: Expected end of input but got keyword ASC at [1:25]",
        ),
    ]);
}

#[test]
fn every_select_list_the_parser_accepts() {
    assert_parses(&[
        "SELECT x FROM t QUALIFY p",
        "select f1, f2 from T QUALIFY row_number() OVER (PARTITION BY f2 ORDER BY f3) = 1",
        "select f1 from T group by all qualify count(*) > 1",
        "select 1 IN ((select 1))",
        "select 1 IN ((select 1), (select 2))",
        "SELECT * EXCEPT (a)",
        "SELECT * REPLACE (1 AS a)",
        "SELECT * EXCEPT (a) REPLACE (1 AS a)",
    ]);
}
