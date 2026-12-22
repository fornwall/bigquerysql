use bigquerysql::{ErrorKind, parse, parse_statements};

#[test]
fn a_bytes_literal_shortened_inside_a_character_shows_a_replacement_character() {
    let sql = format!("SELECT 1 b'{}'", "é".repeat(26));
    let error = parse(&sql).unwrap_err();
    let message = format!(
        "Syntax error: Expected end of input but got bytes literal b'{}\u{fffd}...'",
        "é".repeat(23)
    );
    assert_eq!(error.kind(), ErrorKind::Parse);
    assert_eq!(error.to_string(), format!("{message} at [1:10]"));
    assert_eq!(
        error.caret_string(&sql),
        format!("{message} at [1:10]\n{sql}\n         ^")
    );
}

#[test]
fn a_statement_of_a_list_may_also_end_in_a_semicolon() {
    let sql = "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t FOO";
    let error = parse_statements(sql).next().unwrap().unwrap_err();
    assert_eq!(
        error.to_string(),
        r#"Syntax error: Expected ";" or end of input but got identifier "FOO" at [1:51]"#
    );
}

/// Neither pair is told apart by upstream's tree or by BigQuery's answers, so the tree has no
/// field for it.
#[test]
fn a_word_without_effect_leaves_no_trace_in_the_tree() {
    for (without, with) in [
        (
            "ALTER TABLE t ALTER CONSTRAINT c     ENFORCED",
            "ALTER TABLE t ALTER CONSTRAINT c NOT ENFORCED",
        ),
        (
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(        ))",
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(NO CYCLE))",
        ),
    ] {
        let tree = |sql| format!("{:?}", parse(sql).unwrap());
        assert_eq!(tree(without), tree(with));
    }
}
