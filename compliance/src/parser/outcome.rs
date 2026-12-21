//! Parses corpus cases and renders the trees as the corpus does.

use crate::harness::outcome::{Evaluation, Reason};
use crate::parser::corpus::{self, Case, Mode};
use bigquerysql as fe;
use bigquerysql::Error;
use bigquerysql::ast::visit::Visitable;
use fe::dialect::ErrorExt as _;

pub fn parse_case(case: &Case, snippets: bool) -> Result<String, Error> {
    parse_case_joined_by(case, snippets, corpus::SECTION_SEPARATOR)
}

pub fn parse_case_as_the_reference_joins_it(case: &Case) -> Result<String, Error> {
    parse_case_joined_by(
        case,
        false,
        crate::reference::googlesql_frontend::MULTIPLE_STATEMENT_SEPARATOR,
    )
}

fn parse_case_joined_by(case: &Case, snippets: bool, separator: &str) -> Result<String, Error> {
    let sql = &case.sql;
    if case.config.parse_multiple {
        return multi_statement_case(sql, snippets, separator);
    }
    match case.config.mode {
        Mode::Statement => fe::parse(sql).map(|n| dump(&n, sql, snippets)),
        Mode::Script => fe::parse_script(sql).map(|n| dump(&n, sql, snippets)),
        Mode::Type => fe::parse_type(sql).map(|n| dump(&n, sql, snippets)),
        Mode::Expression => fe::parse_expression(sql).map(|n| dump(&n, sql, snippets)),
    }
}

fn dump<T: Visitable>(node: &T, sql: &str, snippets: bool) -> String {
    if snippets {
        node.debug_string(sql)
    } else {
        node.debug_string_without_snippets(sql)
    }
}

fn multi_statement_case(sql: &str, snippets: bool, separator: &str) -> Result<String, Error> {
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
fn a_parse_multiple_case_is_answered_one_statement_at_a_time() {
    let case = |sql: &str, parse_multiple: bool| {
        let mut case = Case::synthetic("synthetic.test", sql, None);
        case.config.parse_multiple = parse_multiple;
        case
    };

    let two = "select 1;\nselect 2\n";
    let dump = parse_case(&case(two, true), false).expect("both statements parse");
    let (first, second) = dump
        .split_once(corpus::SECTION_SEPARATOR)
        .unwrap_or_else(|| panic!("two sections, got:\n{dump}"));
    assert!(first.starts_with("QueryStatement [0-8]"), "{first}");
    assert!(second.starts_with("QueryStatement [10-18]"), "{second}");
    assert!(!second.contains(corpus::SECTION_SEPARATOR), "{second}");

    let alone = parse_case(&case(two, false), false).expect_err("a trailing statement");
    assert_eq!(
        alone.upstream_string(),
        "ERROR: Syntax error: Expected end of input but got keyword SELECT [at 2:1]",
    );

    let bad = parse_case(&case("select from;\nselect 2\n", true), false)
        .expect_err("the first statement fails");
    assert_eq!(
        bad.upstream_string(),
        "ERROR: Syntax error: SELECT list must not be empty [at 1:8]",
    );

    let reference =
        parse_case_as_the_reference_joins_it(&case(two, true)).expect("both statements parse");
    assert_eq!(
        reference,
        dump.replace(corpus::SECTION_SEPARATOR, "\n\n"),
        "the two joins are the two renderings of one parse. `run_parser_test` writes a `--` line \
         between the statement dumps it records, which is what the corpus comparison reads; \
         googlesql-frontend's PARSE_MULTIPLE root writes a blank line between them, measured \
         2026-08-03 on `SELECT 1; SELECT 2; SELECT 3;`, so that is what the tree-ledger \
         comparison reads. Rendering one and comparing it against the other reports a divergence \
         at every statement boundary.",
    );
    assert_eq!(
        parse_case_as_the_reference_joins_it(&case("select 1\n", true))
            .expect("one statement parses"),
        parse_case(&case("select 1\n", true), false).expect("one statement parses"),
        "a single statement has no boundary to render, so the two joins may not differ there",
    );
}
