//! Parses corpus cases and renders the trees as the corpus does.

use crate::harness::outcome::{Evaluation, Reason};
use crate::parser::ACCEPTS;
use crate::parser::corpus::{self, Case, Root};
use crate::reference::{dump::upstream_error, googlesql_frontend};
use bigquerysql as fe;
use bigquerysql::Error;
use bigquerysql::ast::visit::Visitable;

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
    corpus::without_unread_content(&if snippets {
        node.debug_string(sql)
    } else {
        node.debug_string_without_snippets(sql)
    })
}

fn parse_multiple(sql: &str, snippets: bool, separator: &str) -> Result<String, Error> {
    let mut sections: Vec<String> = Vec::new();
    for statement in fe::parse_script_statements(sql) {
        match statement {
            Ok(node) => sections.push(dump(&node, sql, snippets)),
            Err(e) if sections.is_empty() => return Err(e),
            Err(e) => {
                sections.push(upstream_error(&e));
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

/// Compares our answer with BigQuery's, which is `ACCEPTS` or an error.
pub fn evaluate_against_bigquery(case: &Case, answer: &str) -> Evaluation {
    let ours = match parse_case(case, false) {
        Ok(_) => ACCEPTS.to_owned(),
        Err(e) => upstream_error(&e),
    };
    let theirs = match case.config.root() {
        // A dry run parses a script.
        Root::Statement => answer.replace("end of script", "end of statement"),
        _ => answer.to_owned(),
    };
    Evaluation {
        reason: Some(if ours == theirs {
            Reason::MatchesBigQuery
        } else {
            Reason::BigQueryDiverges
        }),
        expected: theirs,
        actual: ours,
    }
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
