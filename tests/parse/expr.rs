use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_expression_the_parser_refuses() {
    assert_parse_errors(&[
        ("select 1>>>>3", "Syntax error: Unexpected \">>\" at [1:11]"),
        (
            "SELECT 1 % 2",
            "Syntax error: Expected end of input but got \"%\" at [1:10]",
        ),
        (
            "select a like not b",
            "Syntax error: Unexpected keyword NOT at [1:15]",
        ),
        (
            "select a = not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a < not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a > not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a <> not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a != not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a >= not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a <= not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a + not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a - not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a * not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a / not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a ^ not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a & not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a | not b",
            "Syntax error: Unexpected keyword NOT at [1:12]",
        ),
        (
            "select a << not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a >> not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "select a || not b",
            "Syntax error: Unexpected keyword NOT at [1:13]",
        ),
        (
            "SELECT TRUE BETWEEN TRUE AND NOT FALSE",
            "Syntax error: Unexpected keyword NOT at [1:30]",
        ),
        (
            "select -not a",
            "Syntax error: Unexpected keyword NOT at [1:9]",
        ),
        (
            "select +not a",
            "Syntax error: Unexpected keyword NOT at [1:9]",
        ),
        (
            "select ~not a",
            "Syntax error: Unexpected keyword NOT at [1:9]",
        ),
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
