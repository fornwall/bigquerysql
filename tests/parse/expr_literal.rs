use crate::support::{assert_parse_errors, assert_parses, dump};

#[test]
fn every_literal_the_parser_accepts() {
    assert_parses(&[
        r"select R'\q'",
        r"select RB'\q'",
        r"select Br'\q'",
        r#"select R"""\q""""#,
        r"select BR'''\q'''",
        "select range<int64(5)> 'x'",
        "select range<date collate 'und:ci'> 'x'",
        "select range<range<date>> 'x'",
        "select range<date> 'zzz'",
        "select RANGE < DATE > '[2020-01-01, 2020-02-01)'",
        "select RANGE<DATE> r'[2020-01-01, 2020-02-01)'",
        "select RANGE<DATE> \"\"\"[2020-01-01, 2020-02-01)\"\"\"",
        "select range(1, 2)",
        "SELECT 2.m",
        "SELECT 1.BEGIN",
        "WITH RECURSIVE t AS (select 1) WITH DEPTH BETWEEN 1 AND 2 SELECT 1",
        "select 0x0 AS x",
        "select 1 AS x",
        "select 0x1 + 0x2",
        "select 1+2",
        "select 1, 2",
        "select (1)",
        "select 0x0, 0x1",
        "select 1/*c*/x",
        "select 0x1/*c*/x",
        "select 1.5/*c*/x",
        "select NUMERIC '100' `NUMERIC`",
        "select DATE '2020-01-01'",
    ]);
}

#[test]
fn every_literal_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "WITH RECURSIVE t AS (select 1) WITH DEPTH BETWEEN 1x AND 2 SELECT 1",
            "Syntax error: Expected keyword AND but got identifier \"x\" at [1:52]",
        ),
        (
            "WITH RECURSIVE t AS (select 1) WITH DEPTH MAX 3z SELECT 1",
            "Syntax error: Unexpected identifier \"z\" at [1:48]",
        ),
    ]);
}

#[test]
fn float_literal_forms_keep_their_source_spelling() {
    for (sql, text) in [
        ("SELECT 1.", "1."),
        ("SELECT .5", ".5"),
        ("SELECT 1e10", "1e10"),
        ("SELECT 1E1", "1E1"),
        ("SELECT 1E+1", "1E+1"),
        ("SELECT 1.5e-3", "1.5e-3"),
        ("SELECT 1.E1", "1.E1"),
        ("SELECT .1E+1", ".1E+1"),
    ] {
        let d = dump(sql);
        assert!(
            d.contains(&format!("FloatLiteral({text})")),
            "{sql}: expected FloatLiteral({text}), got\n{d}"
        );
    }
}

#[test]
fn null_and_boolean_literals_dump_their_source_image() {
    for (sql, want) in [
        ("select NULL", "NullLiteral(NULL) [7-11] [NULL]"),
        ("select null", "NullLiteral(null) [7-11] [null]"),
        ("select Null", "NullLiteral(Null) [7-11] [Null]"),
        ("select TRUE", "BooleanLiteral(TRUE) [7-11] [TRUE]"),
        ("select True", "BooleanLiteral(True) [7-11] [True]"),
        ("select true", "BooleanLiteral(true) [7-11] [true]"),
        ("select FALSE", "BooleanLiteral(FALSE) [7-12] [FALSE]"),
        ("select false", "BooleanLiteral(false) [7-12] [false]"),
    ] {
        let d = dump(sql);
        assert!(
            d.lines().any(|l| l.trim() == want),
            "expected `{want}` in the dump of `{sql}`:\n{d}"
        );
    }
}
