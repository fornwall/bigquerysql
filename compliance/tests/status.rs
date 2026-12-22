#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use bigquerysql::catalog::TableValuedFunctionArgumentKind;
use bigquerysql::{Catalog, resolved::validate::validate};
use bigquerysql_compliance::analyzer;
use bigquerysql_compliance::corpus::format::{Case, test_files};
use bigquerysql_compliance::harness::report;
use bigquerysql_compliance::parser;
use bigquerysql_compliance::reference::{catalog, dump};

#[test]
fn the_parser_overrides_are_counted_by_cause() {
    assert!(
        parser::score()
            .override_census()
            .into_iter()
            .eq(parser::OVERRIDE_CENSUS.iter().copied()),
        "Review the cases of a changed cause against BigQuery before updating OVERRIDE_CENSUS, \
         listed by:\n  \
         PARSER_GOLDEN_BY_BUCKET=<part of the cause> cargo run -p bigquerysql-compliance",
    );
}

/// Checks that every variant has the output its file records for it, and that every directive is
/// either applied or ignored by name.
fn check_reading<C>(
    cases: &[Case<C>],
    at_least: usize,
    is_read: impl Fn(&Case<C>) -> bool,
    unrecognized: impl Fn(&C) -> &BTreeSet<String>,
) {
    assert!(
        cases.len() > at_least,
        "the corpus has {} cases",
        cases.len()
    );
    let mut wrong: BTreeMap<String, String> = BTreeMap::new();
    for case in cases {
        if case.substitution.is_some() && !is_read(case) {
            wrong.insert("a variant without recorded output".to_owned(), case.key());
        }
        for directive in unrecognized(&case.config) {
            wrong.insert(
                format!("the unrecognized directive [{directive}]"),
                case.key(),
            );
        }
    }
    assert!(wrong.is_empty(), "problems, each with a case: {wrong:#?}");
}

#[test]
fn every_parser_directive_and_variant_is_read() {
    let (cases, _) = parser::corpus::read(&parser::testdata_dir());
    check_reading(
        &cases,
        8_000,
        |case| case.expected.is_some(),
        |config| &config.unrecognized_directives,
    );
    for case in &cases {
        let unlisted = &case.config.features.unlisted;
        assert!(unlisted.is_empty(), "src/features.txt lacks {unlisted:?}");
    }
}

#[test]
fn every_analyzer_directive_and_variant_is_read() {
    check_reading(
        &analyzer::corpus::read(&analyzer::testdata_dir()),
        15_000,
        |case| case.is_recorded,
        |config| &config.unrecognized_directives,
    );
}

#[test]
fn resolved_trees_the_corpus_produces_are_well_formed() {
    let dir = analyzer::testdata_dir();
    let sample = catalog::sample_catalog();
    let cases = analyzer::corpus::read(&dir);

    let mut validated = 0usize;
    let mut violations: Vec<String> = Vec::new();
    let mut by_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
    for case in &cases {
        let Some(stmt) = analyzer::outcome::resolve_case(case, &sample) else {
            continue;
        };
        validated += 1;
        for violation in validate(&stmt) {
            *by_kind.entry(violation.kind.label()).or_insert(0) += 1;
            violations.push(format!("{}\n  {}\n  {}", case.key(), case.sql, violation));
        }
    }
    eprintln!(
        "validated {validated} resolved trees from {} corpus cases",
        cases.len()
    );
    let mut listing = String::new();
    report::some_of(&mut listing, &violations, |out, entry| {
        out.push_str(entry);
        out.push('\n');
    });
    assert!(
        violations.is_empty(),
        "{} well-formedness violation(s) over {validated} resolved trees.\n\
         The analyzer built a tree that breaks an invariant the resolved AST is \
         documented to hold; fix the analyzer, never the check.\n\n\
         By kind: {by_kind:?}\n\n{listing}",
        violations.len(),
    );
}

/// The names and signatures of the table-valued function calls in the recorded trees. The two are
/// on the line of the scan or have a line each.
fn recorded_call_signatures(text: &str) -> BTreeSet<(&str, &str)> {
    let mut signatures = BTreeSet::new();
    let mut names_by_indent = BTreeMap::new();
    for line in text.lines() {
        if let Some((_, fields)) = line.split_once("TVFScan(tvf=") {
            if let Some((name, signature)) = fields.split_once("function_call_signature=") {
                let name = name.split(',').next().unwrap_or(name);
                signatures.insert((name, signature.strip_suffix(')').unwrap_or(signature)));
            }
        } else if let Some((indent, field)) = line.split_once("+-") {
            if let Some(name) = field.strip_prefix("tvf=") {
                names_by_indent.insert(indent, name);
            } else if let Some(signature) = field.strip_prefix("function_call_signature=")
                && let Some(name) = names_by_indent.get(indent)
            {
                signatures.insert((name, signature));
            }
        }
    }
    signatures
}

#[test]
fn the_sample_catalog_has_the_table_names_and_signatures_of_the_recorded_trees() {
    let sample = catalog::sample_catalog();
    let mut wrong = BTreeSet::new();
    let mut signatures_checked = 0;
    for path in test_files(&analyzer::testdata_dir()).expect("a corpus") {
        let text = std::fs::read_to_string(&path).expect("read test file");
        for rest in text.split("table=").skip(1) {
            let recorded = rest.split([',', ')', '\n']).next().unwrap_or(rest);
            if let Ok(table) = sample.find_table(&[recorded])
                && table.name() != recorded
            {
                wrong.insert(format!("{recorded}: {}", table.name()));
            }
        }
        for (name, recorded) in recorded_call_signatures(&text) {
            let Ok(function) = sample.find_table_valued_function(&[name]) else {
                continue;
            };
            let signatures = function.signatures();
            // The recorded signature of these depends on the call.
            let is_concrete = signatures
                .iter()
                .flat_map(|signature| &signature.arguments)
                .all(|argument| {
                    !argument.optional
                        && !matches!(argument.kind, TableValuedFunctionArgumentKind::AnyScalar)
                });
            if !is_concrete {
                continue;
            }
            signatures_checked += 1;
            let mut ours = signatures.iter().map(dump::call_signature_string);
            if !ours.any(|ours| ours == recorded) {
                wrong.insert(format!("{name}: {recorded}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(signatures_checked > 50, "{signatures_checked}");
}
