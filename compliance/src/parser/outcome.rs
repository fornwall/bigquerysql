use crate::harness::all_variants::enum_with_all;
use crate::harness::outcome::ErrorMismatch;
pub use crate::harness::outcome::Reach;
use crate::parser::corpus::{self, Case, Expected, Mode};
use bigquerysql as fe;
use bigquerysql::Error;
use bigquerysql::ast::visit::Visitable;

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
    match case.mode {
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
    for statement in fe::script_statements(sql) {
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

enum_with_all! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum Reason {
        NotUtf8,
        NoExpectedOutput,
        Unsupported,
        UnsupportedButRejected,
        WrongTree,
        NoTree,
        NoError,
        WrongErrorMessage,
        WrongErrorPosition,
        WrongError,
        BigQueryDiverges,
        UnverifiedExpectation,
        GooglesqlFrontendUnasked,
    }
}

impl Reason {
    pub fn reach(self) -> Reach {
        match self {
            Reason::NotUtf8 | Reason::NoExpectedOutput => Reach::Never,

            Reason::UnverifiedExpectation | Reason::GooglesqlFrontendUnasked => Reach::Harness,

            Reason::Unsupported
            | Reason::UnsupportedButRejected
            | Reason::WrongTree
            | Reason::NoTree
            | Reason::NoError
            | Reason::WrongErrorMessage
            | Reason::WrongErrorPosition
            | Reason::WrongError
            | Reason::BigQueryDiverges => Reach::Port,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reason::NotUtf8 => "input is not valid UTF-8",
            Reason::NoExpectedOutput => "no expected output recorded",
            Reason::Unsupported => "Unsupported (not ported yet)",
            Reason::UnsupportedButRejected => {
                "Unsupported claimed, but the input is rejected (nothing to port)"
            }
            Reason::WrongTree => "wrong tree",
            Reason::NoTree => "tree expected, we errored",
            Reason::NoError => "error expected, we parsed",
            Reason::WrongErrorMessage => "wrong error message (position matches)",
            Reason::WrongErrorPosition => "wrong error position (message matches)",
            Reason::WrongError => "wrong error (message and position)",
            Reason::BigQueryDiverges => "diverges from real BigQuery",
            Reason::UnverifiedExpectation => "unverified against real BigQuery",
            Reason::GooglesqlFrontendUnasked => {
                "googlesql-frontend not asked, and its answer is free"
            }
        }
    }
}

#[test]
fn the_only_unreachable_reasons_are_the_ones_with_no_readable_expectation() {
    let unreachable: Vec<_> = Reason::ALL
        .iter()
        .copied()
        .filter(|r| r.reach() == Reach::Never)
        .map(Reason::label)
        .collect();
    assert_eq!(
        unreachable,
        ["input is not valid UTF-8", "no expected output recorded"],
    );
}

#[test]
fn only_an_unasked_question_is_blocked_on_the_harness() {
    let harness: Vec<_> = Reason::ALL
        .iter()
        .copied()
        .filter(|r| r.reach() == Reach::Harness)
        .map(Reason::label)
        .collect();
    assert_eq!(
        harness,
        [
            "unverified against real BigQuery",
            "googlesql-frontend not asked, and its answer is free",
        ],
        "both are a question nobody put, not a gap in the port — but neither may PASS on our \
         own output while googlesql-frontend, which would settle it, is still sitting there unasked",
    );
}

pub type Evaluation = crate::harness::outcome::Evaluation<Reason>;

pub fn evaluate(case: &Case) -> Evaluation {
    let Some(expected) = &case.expected else {
        return Evaluation {
            reason: Some(Reason::NoExpectedOutput),
            expected: String::new(),
            actual: String::new(),
        };
    };
    let expected_text = match expected {
        Expected::Tree(tree) => tree.clone(),
        Expected::Error { line, .. } => line.clone(),
    };
    let (reason, actual) = match (parse_case(case, case.show_location_text), expected) {
        (Ok(dump), Expected::Tree(want)) => {
            let got = dump.trim_end_matches('\n').to_string();
            ((&got != want).then_some(Reason::WrongTree), got)
        }
        (Ok(_), Expected::Error { .. }) => (Some(Reason::NoError), "(parsed successfully)".into()),
        (Err(Error::Unsupported { feature }), expected) => (
            Some(match expected {
                Expected::Tree(_) => Reason::Unsupported,
                Expected::Error { .. } => Reason::UnsupportedButRejected,
            }),
            format!("Unsupported: {feature}"),
        ),
        (Err(e), Expected::Tree(_)) => (Some(Reason::NoTree), e.upstream_string()),
        (
            Err(e),
            Expected::Error {
                line,
                message,
                position,
            },
        ) => {
            let got = e.upstream_string();
            let reason = (&got != line).then(|| {
                match crate::harness::outcome::classify_error(&got, message, position.as_deref()) {
                    ErrorMismatch::Position => Reason::WrongErrorPosition,
                    ErrorMismatch::Message => Reason::WrongErrorMessage,
                    ErrorMismatch::Whole => Reason::WrongError,
                }
            });
            (reason, got)
        }
    };
    Evaluation {
        reason,
        expected: expected_text,
        actual,
    }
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
    let case = |sql: &str, parse_multiple: bool| Case {
        file: "synthetic.test".to_string(),
        sql: sql.to_string(),
        substitution: None,
        occurrence: 1,
        mode: Mode::Statement,
        show_location_text: false,
        config: corpus::Config {
            parse_multiple,
            ..Default::default()
        },
        expected: None,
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
