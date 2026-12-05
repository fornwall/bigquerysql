use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_select_list_the_parser_refuses() {
    assert_parse_errors(&[
        "select all distinct x from t",
        "select distinct all x from t",
        "select distinct distinct x from t",
        "select all all x from t",
        "select as struct distinct 1",
        "select * except () from t",
        "select a.** from t",
        "select a.**b",
        "select a.**[0]",
        "select x.* except()",
        "select x.* replace()",
        "select x.* replace(a as b) except(c)",
        "select a.* as astar from t",
        "select a.* astar from t",
        "select a.*.b",
        "select a.*()",
        "select a.* + 1",
        "select a.* *b",
        "from t |> AGGREGATE s.* ASC",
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
        "SELECT * EXCEPT ALL SELECT 3",
        "SELECT * EXCEPT (a)",
        "SELECT * REPLACE (1 AS a)",
        "SELECT * EXCEPT (a) REPLACE (1 AS a)",
    ]);
}
