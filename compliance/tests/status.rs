#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use bigquerysql::{Catalog, resolved::validate::validate};
use bigquerysql_compliance::analyzer;
use bigquerysql_compliance::corpus::format::{Case, Expected, test_files};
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

#[test]
fn every_fixture_table_is_one_the_corpus_names() {
    let mut recorded: BTreeSet<String> = BTreeSet::new();
    for path in test_files(&analyzer::testdata_dir()) {
        let text = std::fs::read_to_string(&path).expect("read test file");
        for (at, _) in text.match_indices("table=") {
            let rest = &text[at + "table=".len()..];
            let end = rest
                .find([',', ')', '\n'])
                .unwrap_or_else(|| rest.len().min(64));
            recorded.insert(rest[..end].to_string());
        }
    }

    let sample = catalog::sample_catalog();
    let misspelled: Vec<(&String, String)> = recorded
        .iter()
        .filter_map(|name| {
            let table = Catalog::find_table(&sample, &[name.as_str()]).ok()?;
            (table.name() != name.as_str()).then(|| (name, table.name().to_string()))
        })
        .collect();
    assert!(
        misspelled.is_empty(),
        "fixture tables whose spelling disagrees with the corpus \
         (corpus name, fixture name): {misspelled:?}",
    );
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum TvfSpelling {
    ChildLine,
    OneLine,
}

fn recorded_call_signatures(text: &str) -> BTreeSet<(String, TvfSpelling, String)> {
    let mut pairs = BTreeSet::new();
    let mut names_by_indent: BTreeMap<usize, String> = BTreeMap::new();
    for line in text.lines() {
        if let Some(at) = line.find("TVFScan(tvf=") {
            let rest = &line[at + "TVFScan(tvf=".len()..];
            let name = rest.split(',').next().unwrap_or_default();
            if let Some(at) = rest.find("function_call_signature=") {
                let signature = &rest[at + "function_call_signature=".len()..];
                let signature = signature.strip_suffix(')').unwrap_or(signature);
                pairs.insert((
                    name.to_string(),
                    TvfSpelling::OneLine,
                    signature.to_string(),
                ));
            }
            continue;
        }
        let Some(at) = line.find("+-") else { continue };
        let field = &line[at + "+-".len()..];
        if let Some(name) = field.strip_prefix("tvf=") {
            names_by_indent.insert(at, name.to_string());
        } else if let Some(signature) = field.strip_prefix("function_call_signature=")
            && let Some(name) = names_by_indent.get(&at)
        {
            pairs.insert((name.clone(), TvfSpelling::ChildLine, signature.to_string()));
        }
    }
    pairs
}

#[test]
fn every_transcribed_tvf_signature_is_the_one_the_corpus_records() {
    let sample = catalog::sample_catalog();
    let mut recorded: BTreeSet<(String, TvfSpelling, String)> = BTreeSet::new();
    for path in test_files(&analyzer::testdata_dir()) {
        let text = std::fs::read_to_string(&path).expect("read test file");
        recorded.extend(recorded_call_signatures(&text));
    }

    let mut disagreeing: Vec<String> = Vec::new();
    let mut checked: BTreeMap<TvfSpelling, usize> = BTreeMap::new();
    for (name, spelling, payload) in &recorded {
        let Ok(function) = Catalog::find_table_valued_function(&sample, &[name.as_str()]) else {
            continue;
        };
        if function.signatures().iter().any(|signature| {
            signature.arguments.iter().any(|argument| {
                argument.optional
                    || matches!(
                        argument.kind,
                        bigquerysql::catalog::TableValuedFunctionArgumentKind::AnyScalar
                    )
            })
        }) {
            continue;
        }
        *checked.entry(*spelling).or_default() += 1;
        let ours: BTreeSet<String> = function
            .signatures()
            .iter()
            .map(dump::call_signature_string)
            .collect();
        if !ours.contains(payload) {
            disagreeing.push(format!("  upstream {name}: {payload}\n  fixture  {ours:?}"));
        }
    }
    assert!(
        checked.get(&TvfSpelling::ChildLine).is_some_and(|n| *n > 0)
            && checked.get(&TvfSpelling::OneLine).is_some_and(|n| *n > 0),
        "both child-line and one-line TVF signatures must be checked. \
         Counts by spelling: {checked:?}. Recordings: {}",
        analyzer::testdata_dir().display(),
    );
    assert!(
        disagreeing.is_empty(),
        "fixture TVF signatures differ from upstream's `function_call_signature=` recordings \
         (argument and result names, types, and collations). `tvf=` contains only the catalog \
         name; the resolved tree checks the returned relation separately:\n{}",
        disagreeing.join("\n"),
    );
}

#[test]
fn no_case_names_a_conditionally_registered_tvf_upstream_answers_not_found_for() {
    let sample = catalog::sample_catalog();
    let cases = analyzer::corpus::read(&analyzer::testdata_dir());
    for name in catalog::CONDITIONALLY_REGISTERED_UPSTREAM {
        assert!(
            Catalog::find_table_valued_function(&sample, &[name]).is_ok(),
            "{name} is listed as a TVF this fixture supplies unconditionally where upstream \
             registers it behind a feature gate, but the fixture does not supply it at all — \
             a deviation list naming something absent has stopped describing a deviation",
        );
        let naming_it: Vec<&analyzer::corpus::Case> = cases
            .iter()
            .filter(|case| {
                case.sql
                    .to_ascii_lowercase()
                    .contains(&name.to_ascii_lowercase())
            })
            .collect();
        assert!(
            !naming_it.is_empty(),
            "no corpus case names {name} any more, so this guard checks nothing about it — \
             re-derive the list from the `if (LanguageFeatureEnabled(...))` blocks in \
             testdata/sample_catalog_impl.cc before deleting the row",
        );
        let sentence = format!("table-valued function not found: {name}").to_ascii_lowercase();
        let answered_not_found: Vec<String> = naming_it
            .iter()
            .filter(|case| match &case.expected {
                Some(Expected::Error(error)) => error.to_ascii_lowercase().contains(&sentence),
                _ => false,
            })
            .map(|case| case.key())
            .collect();
        assert!(
            answered_not_found.is_empty(),
            "upstream registers {name} only inside `if \
             (LanguageFeatureEnabled(FEATURE_COLLATION_SUPPORT) && \
             LanguageFeatureEnabled(FEATURE_ANNOTATION_FRAMEWORK))` \
             (testdata/sample_catalog_impl.cc), and `run_analyzer_test.cc`'s `GetSampleCatalog` \
             builds and caches one `SampleCatalog` per case `LanguageOptions` — upstream's \
             catalog contents vary per case, where this fixture builds one catalog for all of \
             them and registers {name} unconditionally. That is harmless exactly while no case \
             is recorded with the gate off, and these are: upstream answers `Table-valued \
             function not found` where this fixture resolves, which is the accepting-direction \
             divergence this crate calls its worst failure mode. Gate the fixture registration \
             or decline the name: {answered_not_found:?}",
        );
    }
}
