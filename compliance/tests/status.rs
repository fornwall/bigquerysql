#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use bigquerysql::{Catalog, resolved::validate::validate};
use bigquerysql_compliance::analyzer;
use bigquerysql_compliance::corpus::format;
use bigquerysql_compliance::harness::report;
use bigquerysql_compliance::parser::{self, corpus::Case};
use bigquerysql_compliance::reference::{catalog, dump};

#[test]
fn every_excused_case_is_accounted_for_by_bucket() {
    let run = parser::score();
    assert_eq!(
        run.excuses(),
        parser::OVERRIDE_CENSUS,
        "\nthe number of parser overrides changed. Review cases in new or growing buckets \
         against BigQuery evidence before updating OVERRIDE_CENSUS.\n\
         This count check cannot detect cases exchanged between buckets without changing \
         their sizes. Inspect bucket membership with:\n  \
         PARSER_GOLDEN_BY_BUCKET=<substring of the excuse> cargo run -p bigquerysql-compliance\n  \
         (add PARSER_GOLDEN_BY_BUCKET_LIMIT=0 for a bucket larger than 20.)",
    );
}

#[test]
fn alternation_substitutions_match_upstream() {
    let (cases, _) = parser::corpus::read(&parser::testdata_dir());
    let orphans: Vec<String> = cases
        .iter()
        .filter(|c| c.substitution.is_some() && c.expected.is_none())
        .map(Case::key)
        .collect();
    assert!(
        orphans.is_empty(),
        "{} alternation variant(s) have no recorded output, so our substitution \
         naming disagrees with upstream's. First few:\n{}",
        orphans.len(),
        orphans[..orphans.len().min(10)].join("\n"),
    );
    assert!(
        cases.len() > 8000,
        "expected the full corpus, got {}",
        cases.len()
    );
}

#[test]
fn every_directive_the_parser_corpus_writes_is_recognized() {
    let (cases, _) = parser::corpus::read(&parser::testdata_dir());
    format::assert_every_directive_is_recognized(
        &cases,
        |case| &case.config.unrecognized_directives,
        Case::key,
    );
}

#[test]
fn every_feature_named_by_the_parser_corpus_is_modelled() {
    let (cases, _) = parser::corpus::read(&parser::testdata_dir());
    let mut unmodelled: BTreeSet<&str> = BTreeSet::new();
    for case in &cases {
        unmodelled.extend(case.config.unmodelled_features.iter().map(String::as_str));
    }
    assert!(
        unmodelled.is_empty(),
        "the corpus enables features with no row in LanguageFeature's table: {unmodelled:?}",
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
fn analyzer_alternation_substitutions_match_upstream() {
    let cases = analyzer::corpus::read(&analyzer::testdata_dir());
    let orphans: Vec<String> = cases
        .iter()
        .filter(|c| !c.recorded_group)
        .map(analyzer::corpus::Case::key)
        .collect();
    assert!(
        orphans.is_empty(),
        "{} alternation variant(s) match no group upstream recorded, so our \
         substitution naming disagrees with upstream's. First few:\n{}",
        orphans.len(),
        orphans[..orphans.len().min(10)].join("\n"),
    );
    assert!(
        cases.len() > 15_000,
        "expected the full corpus, got {}",
        cases.len(),
    );
}

#[test]
fn every_directive_the_analyzer_corpus_writes_is_recognized() {
    let cases = analyzer::corpus::read(&analyzer::testdata_dir());
    format::assert_every_directive_is_recognized(
        &cases,
        |case| &case.config.unrecognized_directives,
        analyzer::corpus::Case::key,
    );
}

#[test]
fn every_fixture_table_is_one_the_corpus_names() {
    let dir = analyzer::testdata_dir();
    let mut recorded: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).expect("read testdata dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_none_or(|x| x != "test") {
            continue;
        }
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
    for entry in std::fs::read_dir(analyzer::testdata_dir()).expect("read testdata dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_none_or(|x| x != "test") {
            continue;
        }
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
                Some(analyzer::corpus::Expected::Error { message, .. }) => {
                    message.to_ascii_lowercase().contains(&sentence)
                }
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
