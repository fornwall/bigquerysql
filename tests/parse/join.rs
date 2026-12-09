use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_join_chain_the_parser_accepts() {
    assert_parses(&[
        "select 1 from a join b join c on c1 using (c2)",
        "select 1 from a join b join c join d using (c1) on c2 using (c3)",
        "select 1 from (a join b join c on c1 on c2), d",
        "select 1 from a, (b join c join d on c1 on c2)",
        "select 1 from a, b JOIN (c FULL JOIN d)",
        "select 1 from a CROSS JOIN b ON c1",
        "select 1 from a NATURAL JOIN b ON c1",
        "select 1 from a cross join b on c1 join c on c2",
        "select 1 from a, b cross join c",
        "select 1 from a, b inner join c on x",
        "select 1 from a, b left join c on x",
        "select 1 from a JOIN b",
        "select 1 from a LEFT OUTER JOIN b",
        "select 1 from a NATURAL CROSS JOIN b",
        "select 1 from a NATURAL JOIN b",
        "select 1 from a CROSS LOOKUP JOIN b",
    ]);
}

#[test]
fn every_join_chain_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "select 1 from a JOIN",
            "Syntax error: Unexpected end of statement at [1:21]",
        ),
        (
            "select 1 from a JOIN b ON",
            "Syntax error: Unexpected end of statement at [1:26]",
        ),
        (
            "select 1 from a, b ON x",
            "Syntax error: Expected end of input but got keyword ON at [1:20]",
        ),
        (
            "select 1 from a CROSS OUTER JOIN b",
            "Syntax error: Expected keyword JOIN but got keyword OUTER at [1:23]",
        ),
    ]);
}
