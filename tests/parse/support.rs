use bigquerysql::Error;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{parse, parse_expression, parse_script, parse_type};

pub(crate) fn dump(sql: &str) -> String {
    parse(sql).expect("should parse").debug_string(sql)
}

pub(crate) fn assert_tree(sql: &str, expected: &str) {
    assert_dump(&dump(sql), expected);
}

fn assert_dump(got: &str, expected: &str) {
    assert_eq!(got.trim_end(), expected.trim_end().trim_start_matches('\n'));
}

pub(crate) fn assert_one_tree(sqls: &[&str], why: &str) {
    let (first, rest) = sqls.split_first().expect("a pair to compare");
    let parsed = parse(first).expect("should parse");
    for sql in rest {
        assert_eq!(
            sql.len(),
            first.len(),
            "`{sql}` and `{first}` are compared span for span, so a length difference would fail \
             for a reason that says nothing about the spelling under test: pad them to one width"
        );
        let other = parse(sql).expect("should parse");
        assert_eq!(parsed, other, "`{first}` vs `{sql}`: {why}");
    }
}

pub(crate) type Root = fn(&str) -> Result<(), Error>;

pub(crate) const STATEMENT: Root = |sql| parse(sql).map(drop);
pub(crate) const SCRIPT: Root = |sql| parse_script(sql).map(drop);
pub(crate) const TYPE: Root = |sql| parse_type(sql).map(drop);
pub(crate) const EXPRESSION: Root = |sql| parse_expression(sql).map(drop);

pub(crate) fn assert_parse_errors(sqls: &[&str]) {
    assert_rejected(sqls, STATEMENT, "a Parse error", is_parse);
}

pub(crate) fn assert_script_parse_errors(sqls: &[&str]) {
    assert_rejected(sqls, SCRIPT, "a Parse error", is_parse);
}

pub(crate) fn assert_type_parse_errors(sqls: &[&str]) {
    assert_rejected(sqls, TYPE, "a Parse error", is_parse);
}

pub(crate) fn assert_expression_parse_errors(sqls: &[&str]) {
    assert_rejected(sqls, EXPRESSION, "a Parse error", is_parse);
}

pub(crate) fn assert_unsupported(sqls: &[&str]) {
    assert_rejected(sqls, STATEMENT, "Unsupported", is_unsupported);
}

pub(crate) fn assert_script_unsupported(sqls: &[&str]) {
    assert_rejected(sqls, SCRIPT, "Unsupported", is_unsupported);
}

pub(crate) fn assert_expression_unsupported(sqls: &[&str]) {
    assert_rejected(sqls, EXPRESSION, "Unsupported", is_unsupported);
}

pub(crate) fn assert_parse_error_messages(cases: &[(&str, &str)]) {
    assert_error_messages(cases, STATEMENT, "a Parse error", is_parse);
}

pub(crate) fn assert_parse_error_messages_and_bigquery(cases: &[(&str, &str, &str)], why: &str) {
    let upstream: Vec<(&str, &str)> = cases.iter().map(|(sql, up, _)| (*sql, *up)).collect();
    assert_error_messages(&upstream, STATEMENT, "a Parse error", is_parse);
    assert_all(cases, "the service's own reply", |(sql, _, service)| {
        let got = parse(sql)
            .expect_err("the upstream assertion above already refused it")
            .bigquery_string();
        if got == *service {
            return Ok(());
        }
        Err(format!(
            "for `{sql}`:\n    expected `{service}`\n    got      `{got}`\n  {why}"
        ))
    });
}

pub(crate) fn assert_lex_error_messages(cases: &[(&str, &str)]) {
    assert_error_messages(cases, STATEMENT, "a Lex error", is_lex);
}

fn assert_all<'a, T: 'a>(
    cases: impl IntoIterator<Item = &'a T>,
    label: &str,
    check: impl Fn(&T) -> Result<(), String>,
) {
    let cases = cases.into_iter();
    let mut total = 0usize;
    let mut failures = Vec::new();
    for case in cases {
        total += 1;
        if let Err(message) = check(case) {
            failures.push(message);
        }
    }
    assert!(
        failures.is_empty(),
        "{label}: {} of {total} case(s) failed:\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
}

fn assert_error_messages(cases: &[(&str, &str)], root: Root, want: &str, pred: fn(&Error) -> bool) {
    assert_all(cases, want, |(sql, expected)| match root(sql) {
        Ok(()) => Err(format!("expected {want} for `{sql}`, but it parsed")),
        Err(err) if !pred(&err) => Err(format!("expected {want} for `{sql}`: {err:?}")),
        Err(err) if err.upstream_string() != *expected => Err(format!(
            "for `{sql}`: expected `{expected}`, got `{}`",
            err.upstream_string()
        )),
        Err(_) => Ok(()),
    });
}

pub(crate) fn assert_parses(sqls: &[&str]) {
    assert_accepted(sqls, STATEMENT);
}

pub(crate) fn assert_script_parses(sqls: &[&str]) {
    assert_accepted(sqls, SCRIPT);
}

fn assert_accepted(sqls: &[&str], root: Root) {
    assert_all(sqls, "should parse", |sql| match root(sql) {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("expected `{sql}` to parse, got {err:?}")),
    });
}

pub(crate) use crate::sink::Sink;

#[track_caller]
pub(crate) fn parses_clones_and_dumps(
    sql: &str,
    min_dump_lines: usize,
) -> bigquerysql::ast::Statement {
    let stmt = parse(sql).expect("a long input parses");
    assert!(
        stmt == stmt.clone(),
        "a clone of a long input differs from it"
    );
    let dump = stmt.debug_string(sql);
    assert!(
        dump.lines().count() > min_dump_lines,
        "the dump is truncated: {} lines, wanted more than {min_dump_lines}",
        dump.lines().count(),
    );
    stmt
}

pub(crate) fn renders_and_drops_on_a_small_stack(
    stmts: Vec<bigquerysql::ast::Statement>,
    min_bytes: usize,
    alternate: bool,
) {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            for stmt in &stmts {
                let mut sink = Sink(0);
                if alternate {
                    std::fmt::write(&mut sink, format_args!("{stmt:#?}"))
                } else {
                    std::fmt::write(&mut sink, format_args!("{stmt:?}"))
                }
                .expect("Debug renders");
                assert!(
                    sink.0 > min_bytes,
                    "the rendering is truncated: {} bytes, wanted more than {min_bytes}",
                    sink.0
                );
            }
            drop(stmts);
        })
        .expect("spawn")
        .join()
        .expect("rendering a deep tree overflowed the stack");
}

fn is_parse(e: &Error) -> bool {
    matches!(e, Error::Parse { .. })
}

fn is_lex(e: &Error) -> bool {
    matches!(e, Error::Lex { .. })
}

fn is_unsupported(e: &Error) -> bool {
    matches!(e, Error::Unsupported { .. })
}

fn assert_rejected(sqls: &[&str], root: Root, want: &str, pred: fn(&Error) -> bool) {
    assert_all(sqls, want, |sql| match root(sql) {
        Ok(()) => Err(format!("expected {want} for `{sql}`, but it parsed")),
        Err(err) if pred(&err) => Ok(()),
        Err(err) => Err(format!("expected {want} for `{sql}`, got {err:?}")),
    });
}
