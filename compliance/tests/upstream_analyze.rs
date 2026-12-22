#![forbid(unsafe_code)]

//! Compares the resolved trees of `upstream_analyze/cases.txt` with GoogleSQL's.

use bigquerysql::ErrorKind;
use bigquerysql_compliance::harness::report::diff_block;
use bigquerysql_compliance::reference::catalog::sample_catalog;
use bigquerysql_compliance::reference::dump::upstream_error;
use bigquerysql_compliance::reference::googlesql_frontend::{Client, compare, resolved_tree};
use std::collections::{BTreeMap, BTreeSet};

struct Case {
    sql: &'static str,
    /// The comparison that a `KNOWN` line expects, and why.
    known: Option<(&'static str, &'static str)>,
}

fn cases() -> impl Iterator<Item = Case> {
    let lines = include_str!("upstream_analyze/cases.txt").lines();
    let lines = lines.map(str::trim);
    let lines = lines.filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines.map(|line| {
        let Some(known) = line.strip_prefix("KNOWN ") else {
            return Case {
                sql: line,
                known: None,
            };
        };
        let (known, sql) = known.split_once(": ").expect(line);
        Case {
            sql,
            known: Some(known.split_once(' ').expect(line)),
        }
    })
}

#[test]
#[ignore = "runs googlesql-frontend"]
fn resolved_trees_match_the_reference_implementation() {
    let catalog = sample_catalog();
    let mut client = Client::spawn();
    let mut counts = BTreeMap::<_, usize>::new();
    let mut wrong = String::new();
    for Case { sql, known } in cases() {
        let (ours, theirs) = (resolved_tree(sql, &catalog), client.analyze(sql));
        let comparison = compare(&ours, &theirs);
        *counts.entry(comparison).or_default() += 1;
        let is_expected = match known {
            Some((expected, _)) => comparison == expected,
            None => ["SAME-TREE", "SAME-ERROR", "BIGQUERY-RESTRICTION"].contains(&comparison),
        };
        if !is_expected {
            let ours = ours.unwrap_or_else(|error| upstream_error(&error));
            let difference = diff_block(ours.trim_end(), theirs.text());
            wrong.push_str(&format!("{comparison}, {known:?}: {sql}\n{difference}\n"));
        }
    }
    println!("{counts:?}");
    assert!(
        wrong.is_empty(),
        "Fix each difference (- ours, + GoogleSQL's), or expect it with a KNOWN line, whose \
         prefix goes when there is no difference any more:\n{wrong}"
    );
}

#[test]
fn every_case_is_a_valid_statement_and_there_once() {
    let mut seen = BTreeSet::new();
    for Case { sql, known } in cases() {
        assert!(!sql.ends_with(';'), "{sql}");
        if let Err(error) = bigquerysql::parse(sql) {
            let is_syntax_error = matches!(error.kind(), ErrorKind::Lex | ErrorKind::Parse);
            assert!(!is_syntax_error, "{sql}: {error}");
        }
        assert!(seen.insert(sql), "twice: {sql}");
        assert!(known.is_none_or(|(_, why)| why.len() > 8), "{sql}");
    }
}
