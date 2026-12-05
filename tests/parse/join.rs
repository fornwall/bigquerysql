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
        "select 1 from a JOIN",
        "select 1 from a JOIN b ON",
        "select 1 from a, b ON x",
        "select 1 from a CROSS OUTER JOIN b",
    ]);
}
