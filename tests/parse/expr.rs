use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_expression_the_parser_refuses() {
    assert_parse_errors(&[
        "select 1>>>>3",
        "SELECT 1 % 2",
        "select a like not b",
        "select a = not b",
        "select a < not b",
        "select a > not b",
        "select a <> not b",
        "select a != not b",
        "select a >= not b",
        "select a <= not b",
        "select a + not b",
        "select a - not b",
        "select a * not b",
        "select a / not b",
        "select a ^ not b",
        "select a & not b",
        "select a | not b",
        "select a << not b",
        "select a >> not b",
        "select a || not b",
        "SELECT TRUE BETWEEN TRUE AND NOT FALSE",
        "select -not a",
        "select +not a",
        "select ~not a",
    ]);
    assert_parses(&[
        "select a = (not b)",
        "select 1 + (not x)",
        "select -(not a)",
        "select not not a",
        "select a AND not b",
        "select a OR not b",
        "select col BETWEEN (NOT a) AND b",
        "select a IS DISTINCT FROM not b",
    ]);
}

#[test]
fn every_expression_the_parser_accepts() {
    assert_parses(&[
        "select 1 < 2",
        "select 1 <= 2",
        "select 1 >= 2",
        "select 1 << 2",
        "select 1 >> 2",
        "SELECT MOD(1, 2)",
    ]);
}
