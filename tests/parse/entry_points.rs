use bigquerysql::Result;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{
    parse, parse_expression, parse_script, parse_script_statements, parse_statements, parse_type,
};

#[track_caller]
fn agreed_error(sql: &str) -> String {
    let parse = error_of(parse(sql), sql, "parse");
    let script = error_of(parse_script(sql), sql, "parse_script");
    let walk = error_of(
        parse_statements(sql).collect::<Result<Vec<_>>>(),
        sql,
        "statements",
    );
    let script_walk = error_of(
        parse_script_statements(sql).collect::<Result<Vec<_>>>(),
        sql,
        "script_statements",
    );
    assert_eq!(parse, script, "parse vs parse_script disagree on {sql:?}");
    assert_eq!(parse, walk, "parse vs statements disagree on {sql:?}");
    assert_eq!(
        parse, script_walk,
        "parse vs script_statements disagree on {sql:?}"
    );
    parse
}

#[track_caller]
fn assert_agreed(sql: &str, expected: &str) {
    assert_eq!(
        agreed_error(sql),
        format!("ERROR: Syntax error: {expected}"),
        "{sql:?}"
    );
}

#[track_caller]
fn error_of<T>(result: Result<T>, sql: &str, root: &str) -> String {
    match result {
        Ok(_) => panic!("{root} accepted {sql:?}, which the service rejects"),
        Err(err) => err.upstream_string(),
    }
}

#[test]
fn the_unlexable_text_may_be_arbitrarily_far_past_the_syntax_error() {
    for (sql, expected) in [
        (
            "SELECT ) FROM t WHERE a=1 AND 'abc",
            "Unexpected \")\" [at 1:8]",
        ),
        ("SELECT ); 'abc", "Unexpected \")\" [at 1:8]"),
        ("SELECT $", "Unexpected \"$\" [at 1:8]"),
    ] {
        assert_agreed(sql, expected);
    }
}

#[test]
fn every_lexical_error_family_defers_to_the_syntax_error() {
    for tail in [
        "'abc", "'''abc", "b'abc", "r'abc", "`abc", "/* abc", "``", "\u{a1}", "'\\q'", "'\\q",
    ] {
        assert_agreed(
            &format!("SELECT 1 FROM t WHERE ) AND {tail}"),
            "Unexpected \")\" [at 1:23]",
        );
    }
}

#[test]
fn each_lexical_error_the_parser_reaches_keeps_its_own_words() {
    for (sql, expected) in [
        ("SELECT 1 FROM 'abc", "Unclosed string literal [at 1:15]"),
        ("SELECT 1 'abc", "Unclosed string literal [at 1:10]"),
        ("SELECT 1; 'abc", "Unclosed string literal [at 1:11]"),
        (
            "SELECT 1 FROM t QUALIFY 'abc",
            "Unclosed string literal [at 1:25]",
        ),
        (
            "SELECT CAST(1 AS STRING FORMAT 'abc",
            "Unclosed string literal [at 1:32]",
        ),
        (
            "SELECT '''abc",
            "Unclosed triple-quoted string literal [at 1:8]",
        ),
        ("SELECT b'abc", "Unclosed bytes literal [at 1:8]"),
        ("SELECT r'abc", "Unclosed raw string literal [at 1:8]"),
        ("SELECT `abc", "Unclosed identifier literal [at 1:8]"),
        ("SELECT /* abc", "Unclosed comment [at 1:8]"),
        ("SELECT ``", "Invalid empty identifier [at 1:8]"),
        (
            "SELECT \u{a1}",
            "Illegal input character \"\\302\" [at 1:8]",
        ),
        ("SELECT '\\q'", "Illegal escape sequence: \\q [at 1:9]"),
    ] {
        assert_agreed(sql, expected);
    }
}

#[test]
fn the_abutting_alias_is_a_token_and_the_roots_still_agree_on_it() {
    for sql in ["SELECT 1abc", "SELECT 0x", "SELECT 1abc'unclosed"] {
        assert_agreed(sql, "Missing whitespace between literal and alias [at 1:9]");
    }
    for tail in ["1abc", "0x"] {
        assert_agreed(
            &format!("SELECT 1 FROM t WHERE ) AND {tail}"),
            "Unexpected \")\" [at 1:23]",
        );
    }
}

#[test]
fn the_bare_type_and_expression_roots_defer_the_same_way() {
    for (sql, expected) in [
        (
            "INT64 'abc",
            "ERROR: Syntax error: Unclosed string literal [at 1:7]",
        ),
        (
            "ARRAY<INT64 'abc",
            "ERROR: Syntax error: Unclosed string literal [at 1:13]",
        ),
    ] {
        assert_eq!(error_of(parse_type(sql), sql, "parse_type"), expected);
    }
    for (sql, expected) in [
        (
            "1 + 'abc",
            "ERROR: Syntax error: Unclosed string literal [at 1:5]",
        ),
        (
            "1 + ) 'abc",
            "ERROR: Syntax error: Unexpected \")\" [at 1:5]",
        ),
    ] {
        assert_eq!(
            error_of(parse_expression(sql), sql, "parse_expression"),
            expected
        );
    }
}

#[test]
fn the_resumable_walk_still_yields_what_it_parsed_first() {
    let sql = "SELECT 1; SELECT 'abc";
    let mut it = parse_statements(sql);
    let first = it.next_statement().unwrap().unwrap();
    assert_eq!(&sql[first.span.start..first.span.end], "SELECT 1");
    assert_eq!(
        it.next_statement().unwrap_err().upstream_string(),
        "ERROR: Syntax error: Unclosed string literal [at 1:18]"
    );
    assert_eq!(
        parse(sql).unwrap_err().upstream_string(),
        "ERROR: Syntax error: Expected end of input but got keyword SELECT [at 1:11]"
    );
}

#[test]
fn the_script_root_reports_its_leftover_token_not_the_lexical_error() {
    assert_eq!(
        parse_script("SELECT 1; SELECT 2 SELECT 3 'abc")
            .unwrap_err()
            .upstream_string(),
        "ERROR: Syntax error: Expected end of input but got keyword SELECT [at 1:20]"
    );
}

#[track_caller]
fn statement_root_error(sql: &str) -> String {
    let parse = error_of(parse(sql), sql, "parse");
    let walk = error_of(
        parse_statements(sql).collect::<Result<Vec<_>>>(),
        sql,
        "statements",
    );
    assert_eq!(parse, walk, "parse vs statements disagree on {sql:?}");
    parse
}

#[track_caller]
fn expression_root_error(sql: &str) -> String {
    error_of(parse_expression(sql), sql, "parse_expression")
}

#[test]
fn a_script_label_reads_the_same_at_every_start_symbol() {
    for (sql, rejection) in [
        (
            "lbl: BEGIN END",
            "ERROR: Syntax error: Unexpected \"lbl\" [at 1:1]",
        ),
        (
            "`x`: BEGIN END",
            "ERROR: Syntax error: Unexpected \"`x`\" [at 1:1]",
        ),
        (
            "table: LOOP END LOOP",
            "ERROR: Syntax error: Unexpected \"table\" [at 1:1]",
        ),
        (
            "export: BEGIN END",
            "ERROR: Syntax error: Unexpected \"export\" [at 1:1]",
        ),
        (
            "execute: BEGIN END",
            "ERROR: Syntax error: Unexpected \"execute\" [at 1:1]",
        ),
        (
            "truncate: BEGIN END",
            "ERROR: Syntax error: Unexpected \"truncate\" [at 1:1]",
        ),
        (
            "load: BEGIN END",
            "ERROR: Syntax error: Unexpected \"load\" [at 1:1]",
        ),
        (
            "undrop: BEGIN END",
            "ERROR: Syntax error: Unexpected \"undrop\" [at 1:1]",
        ),
        (
            "select: BEGIN END",
            "ERROR: Reserved keyword 'select' may not be used as a label name \
             without backticks [at 1:1]",
        ),
        (
            "from: FOR x IN (SELECT 1) DO END FOR",
            "ERROR: Reserved keyword 'from' may not be used as a label name \
             without backticks [at 1:1]",
        ),
        (
            "except: BEGIN END",
            "ERROR: Reserved keyword 'except' may not be used as a label name \
             without backticks [at 1:1]",
        ),
    ] {
        assert_eq!(
            statement_root_error(sql),
            rejection,
            "the statement root owns no script statement, so upstream's \
             `sql_statement` start symbol rejects the label token: {sql:?}",
        );
        assert_eq!(
            expression_root_error(sql),
            rejection,
            "and `standalone_expression` rejects the very same token: {sql:?}",
        );
        assert!(
            parse_script(sql).is_ok() || rejection.starts_with("ERROR: Reserved keyword"),
            "only a reserved label keeps the script root from accepting {sql:?}",
        );
    }
}

#[test]
fn a_label_after_a_semicolon_reads_as_a_label_in_every_root() {
    let sql = "SELECT 1; select: BEGIN END";
    let reserved = "ERROR: Reserved keyword 'select' may not be used as a label name \
                    without backticks [at 1:11]";
    let mut walk = parse_statements(sql);
    walk.next_statement()
        .expect("the first statement parses")
        .expect("and is a statement");
    assert_eq!(
        walk.next_statement().unwrap_err().upstream_string(),
        reserved,
        "upstream answers the same for the second statement of \
         `SELECT 1; select: BEGIN END` (googlesql-frontend, parse root PARSE_MULTIPLE)",
    );
    assert_eq!(parse_script(sql).unwrap_err().upstream_string(), reserved,);
    assert_eq!(
        parse(sql).unwrap_err().upstream_string(),
        reserved,
        "one statement is all the statement root takes, and the reserved-label \
         sentence outranks the expectation list there just as it does in \
         parser_internal.cc, which returns it before reading expectations at all",
    );
    assert_eq!(
        parse("SELECT 1; lbl: BEGIN END")
            .unwrap_err()
            .upstream_string(),
        "ERROR: Syntax error: Expected end of input but got \"lbl\" [at 1:11]",
        "an unreserved label leaves the expectation list to speak, over the label token",
    );
}
