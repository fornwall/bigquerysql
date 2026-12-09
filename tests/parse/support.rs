use crate::nestings::ParseRoot;
use crate::sink::Sink;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{ErrorKind, parse};

pub(crate) fn dump(sql: &str) -> String {
    parse(sql).expect("should parse").debug_string(sql)
}

pub(crate) fn assert_tree(sql: &str, expected: &str) {
    assert_eq!(
        dump(sql).trim_end(),
        expected.trim_end().trim_start_matches('\n')
    );
}

/// Checks that every spelling in `sqls` parses to the same tree as the first.
pub(crate) fn assert_one_tree(sqls: &[&str]) {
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
        assert_eq!(parsed, other, "`{first}` vs `{sql}`");
    }
}

pub(crate) fn assert_parses(sqls: &[&str]) {
    assert_accepts(ParseRoot::Statement, sqls);
}

/// Checks that each statement is refused by the parser's nesting guard.
pub(crate) fn assert_too_deep(sqls: &[&str]) {
    assert_all(sqls, |sql| match parse(sql) {
        Err(err)
            if err.kind() == ErrorKind::Parse
                && err.message() == "Syntax error: input nests deeper than 128 levels" =>
        {
            Ok(())
        }
        other => Err(format!(
            "expected `{sql}` to nest too deep, got {:?}",
            other.map(drop)
        )),
    });
}

pub(crate) fn assert_accepts(root: ParseRoot, sqls: &[&str]) {
    assert_all(sqls, |sql| match root.parse(sql) {
        Ok(_) => Ok(()),
        Err(err) => Err(format!("expected {root:?} to accept `{sql}`, got {err:?}")),
    });
}

pub(crate) fn assert_rejects(root: ParseRoot, kind: ErrorKind, sqls: &[&str]) {
    assert_all(sqls, |sql| match root.parse(sql) {
        Ok(_) => Err(format!(
            "expected a {kind:?} error for `{sql}`, but {root:?} accepted it"
        )),
        Err(err) if err.kind() == kind => Ok(()),
        Err(err) => Err(format!(
            "expected a {kind:?} error for `{sql}`, got {err:?}"
        )),
    });
}

/// Checks that each statement fails to parse with the given error, as BigQuery prints it.
pub(crate) fn assert_parse_errors(cases: &[(&str, &str)]) {
    assert_all(cases, |(sql, reply)| match parse(sql) {
        Ok(_) => Err(format!("expected a parse error for `{sql}`, but it parsed")),
        Err(err) if err.kind() != ErrorKind::Parse => {
            Err(format!("expected a parse error for `{sql}`, got {err:?}"))
        }
        Err(err) if err.to_string() != *reply => Err(format!(
            "for `{sql}`:\n    expected `{reply}`\n    got      `{err}`"
        )),
        Err(_) => Ok(()),
    });
}

fn assert_all<T>(cases: &[T], check: impl Fn(&T) -> Result<(), String>) {
    let failures: Vec<String> = cases.iter().filter_map(|case| check(case).err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} case(s) failed:\n  {}",
        failures.len(),
        cases.len(),
        failures.join("\n  ")
    );
}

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
