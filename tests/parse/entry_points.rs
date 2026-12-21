use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{
    Result, parse, parse_expression, parse_script, parse_script_statements, parse_statements,
};

/// The outcome of [`parse`], whose error the other entry points for statements must agree with.
pub(crate) fn parse_with_all(sql: &str) -> Result<String> {
    let result = parse(sql);
    let error = result.as_ref().err();
    assert_eq!(parse_script(sql).as_ref().err(), error);
    let others = [
        parse_statements(sql).find_map(Result::err),
        parse_script_statements(sql).find_map(Result::err),
    ];
    assert_eq!(others.each_ref().map(Option::as_ref), [error; 2]);
    Ok(result?.debug_string(sql))
}

pub(crate) fn error<T>(result: Result<T>) -> String {
    result.map(drop).unwrap_err().to_string()
}

#[test]
fn statements_before_an_error_are_returned() {
    let sql = "SELECT 1; SELECT 'abc";
    let mut statements = parse_statements(sql);
    let first = statements.next().unwrap().unwrap();
    assert_eq!(first.span.text(sql), "SELECT 1");
    assert_eq!(
        error(statements.next().unwrap()),
        "Syntax error: Unclosed string literal at [1:18]"
    );
}

#[test]
fn only_a_script_has_labels_and_none_of_them_is_a_reserved_keyword() {
    for sql in [
        "lbl: BEGIN END",
        "`x`: BEGIN END",
        "table: LOOP END LOOP",
        "export: BEGIN END",
        "execute: BEGIN END",
        "truncate: BEGIN END",
        "load: BEGIN END",
        "undrop: BEGIN END",
        "select: BEGIN END",
        "from: FOR x IN (SELECT 1) DO END FOR",
        "except: BEGIN END",
    ] {
        let (label, _) = sql.split_once(':').unwrap();
        let reserved = ["select", "from", "except"].contains(&label);
        let expected = if reserved {
            format!(
                "Reserved keyword '{label}' may not be used as a label name without backticks \
                 at [1:1]"
            )
        } else {
            format!("Syntax error: Unexpected \"{label}\" at [1:1]")
        };
        assert_eq!(error(parse(sql)), expected);
        assert_eq!(error(parse_expression(sql)), expected);
        let statements: Result<Vec<_>> = parse_statements(sql).collect();
        assert_eq!(error(statements), expected);
        assert_eq!(parse_script(sql).is_err(), reserved, "{sql}");
    }
}

#[test]
fn a_reserved_label_after_a_semicolon_is_the_error_of_every_entry_point() {
    let sql = "SELECT 1; select: BEGIN END";
    let mut statements = parse_statements(sql);
    statements.next().unwrap().unwrap();
    for error in [
        error(statements.next().unwrap()),
        error(parse_script(sql)),
        error(parse(sql)),
    ] {
        assert_eq!(
            error,
            "Reserved keyword 'select' may not be used as a label name without backticks \
             at [1:11]"
        );
    }
}
