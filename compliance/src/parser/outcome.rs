//! Parses corpus cases and renders the trees as the corpus does.

use crate::harness::outcome::{Evaluation, Reason};
use crate::parser::corpus::{self, Case, Root};
use crate::reference::googlesql_frontend;
use bigquerysql as fe;
use bigquerysql::Error;
use bigquerysql::ast::visit::Visitable;
use fe::dialect::ErrorExt as _;

/// The tree of a case, with the source text of its nodes if `snippets`.
pub fn parse_case(case: &Case, snippets: bool) -> Result<String, Error> {
    let separator = corpus::SECTION_SEPARATOR;
    parse(&case.sql, case.config.root(), snippets, separator)
}

/// The tree that googlesql-frontend gives for the same request.
pub fn parse_as_googlesql_frontend(sql: &str, root: Root) -> Result<String, Error> {
    parse(sql, root, false, googlesql_frontend::STATEMENT_SEPARATOR)
}

fn parse(sql: &str, root: Root, snippets: bool, separator: &str) -> Result<String, Error> {
    match root {
        Root::Statement => fe::parse(sql).map(|n| dump(&n, sql, snippets)),
        Root::Script => fe::parse_script(sql).map(|n| dump(&n, sql, snippets)),
        Root::Type => fe::parse_type(sql).map(|n| dump(&n, sql, snippets)),
        Root::Expression => fe::parse_expression(sql).map(|n| dump(&n, sql, snippets)),
        Root::Multiple => parse_multiple(sql, snippets, separator),
    }
}

fn dump<T: Visitable>(node: &T, sql: &str, snippets: bool) -> String {
    if snippets {
        node.debug_string(sql)
    } else {
        node.debug_string_without_snippets(sql)
    }
}

fn parse_multiple(sql: &str, snippets: bool, separator: &str) -> Result<String, Error> {
    let mut sections: Vec<String> = Vec::new();
    for statement in fe::parse_script_statements(sql) {
        match statement {
            Ok(node) => sections.push(dump(&node, sql, snippets)),
            Err(e) if sections.is_empty() => return Err(e),
            Err(e) => {
                sections.push(e.upstream_string());
                break;
            }
        }
    }
    Ok(sections
        .iter()
        .map(|s| s.trim_end_matches('\n'))
        .collect::<Vec<&str>>()
        .join(separator))
}

pub fn evaluate(case: &Case) -> Evaluation {
    let Some(expected) = &case.expected else {
        return Evaluation {
            reason: Some(Reason::NoExpectedOutput),
            expected: String::new(),
            actual: String::new(),
        };
    };
    let answer = parse_case(case, case.config.show_location_text);
    let parsed = (Reason::NoSyntaxError, "(parsed successfully)");
    Evaluation::new(answer, expected, parsed)
}

#[test]
fn a_snippet_free_dump_keeps_the_span_and_drops_the_snippet() {
    let sql = "select `a [b] c` from t";
    let stmt = fe::parse(sql).expect("should parse");
    let stripped = stmt.debug_string_without_snippets(sql);

    for line in stripped.lines() {
        let span = line.rsplit(" [").next().expect("a span");
        let (start, end) = span
            .strip_suffix(']')
            .and_then(|s| s.split_once('-'))
            .unwrap_or_else(|| panic!("{line}"));
        assert!(start.parse::<usize>().unwrap() <= end.parse::<usize>().unwrap());
    }
    assert!(
        stripped.contains("Identifier(`a [b] c`) [7-16]\n"),
        "{stripped}",
    );

    let full = stmt.debug_string(sql);
    assert_eq!(full.lines().count(), stripped.lines().count());
    for (full, stripped) in full.lines().zip(stripped.lines()) {
        assert!(full.starts_with(stripped), "{full} / {stripped}");
    }
}

#[test]
fn several_statements_have_a_tree_each_up_to_the_first_error() {
    let two = "select 1;\nselect 2\n";
    let separator = corpus::SECTION_SEPARATOR;
    let trees = parse(two, Root::Multiple, false, separator).expect("both statements parse");
    let trees: Vec<_> = trees.split(separator).collect();
    let [first, second] = trees[..] else {
        panic!("{trees:?}");
    };
    assert!(first.starts_with("QueryStatement [0-8]"), "{first}");
    assert!(second.starts_with("QueryStatement [10-18]"), "{second}");
    // googlesql-frontend has a blank line between them, as measured on 2026-08-03 with
    // `SELECT 1; SELECT 2; SELECT 3;`.
    assert_eq!(
        parse_as_googlesql_frontend(two, Root::Multiple).expect("both statements parse"),
        format!("{first}\n\n{second}"),
    );
    for (root, sql, message) in [
        (
            Root::Statement,
            two,
            "Expected end of input but got keyword SELECT [at 2:1]",
        ),
        (
            Root::Multiple,
            "select from;\nselect 2\n",
            "SELECT list must not be empty [at 1:8]",
        ),
    ] {
        let error = parse(sql, root, false, separator).expect_err(sql);
        assert_eq!(
            error.upstream_string(),
            format!("ERROR: Syntax error: {message}")
        );
    }
}
