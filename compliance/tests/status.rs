#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use bigquerysql::{Catalog, resolved::validate::validate};
use bigquerysql_compliance::analyzer;
use bigquerysql_compliance::corpus::format;
use bigquerysql_compliance::harness::{report, status};
use bigquerysql_compliance::parser::{self, corpus::Case};
use bigquerysql_compliance::reference::{catalog, dump};

/// Regeneration renders the whole file, header included, so a committed file
/// in any other shape is one `--update` would rewrite with no row changing.
#[test]
fn every_committed_status_file_is_the_one_its_generator_writes() {
    for tier in [parser::TIER, analyzer::TIER] {
        let committed = status::read_committed(tier).unwrap_or_else(|why| panic!("{why}"));
        if let Some(failure) = status::unwritten(tier, &committed.text, &committed.rows) {
            panic!("{failure}");
        }
    }
}

/// Pin divergence counts so additions and removals require review. Regeneration
/// preserves each rationale only while its recorded failure still matches.
#[test]
fn every_argued_failure_is_counted_in_its_tier() {
    for (tier, divergences) in [(parser::TIER, 0), (analyzer::TIER, 123)] {
        let pinned = status::read(tier).unwrap_or_else(|why| panic!("{why}"));
        let counts = status::counts(&pinned);
        assert_eq!(counts.divergences, divergences, "{}: {counts:?}", tier.name);
        for (key, row) in &pinned {
            if row.reason.starts_with(status::DIVERGENCE) {
                assert!(
                    row.reason.contains(status::MEASURED),
                    "{}: {key} argues a divergence without recording the failure it \
                     answers, so the argument cannot go stale visibly",
                    tier.name,
                );
            }
        }
    }
}

#[test]
fn committed_parser_rows_match_a_full_run() {
    let run = parser::score();
    assert_eq!(
        run.counts().passing + run.breakdown.values().sum::<usize>(),
        run.total(),
        "every case must be passing or counted under exactly one reason",
    );
    assert_eq!(
        run.counts().total,
        run.total(),
        "the pinned rows must cover the same cases the report counts, the unreadable files' \
         included",
    );
    let never: usize = run
        .breakdown
        .iter()
        .filter(|(reason, _)| reason.reach() == parser::outcome::Reach::Never)
        .map(|(_, count)| count)
        .sum();
    assert_eq!(
        run.unreachable
            .values()
            .map(|(cases, _)| cases)
            .sum::<usize>(),
        never,
        "the out-of-reach rows must account for every case counted under an out-of-reach reason",
    );
    assert_eq!(
        run.counts().ignored,
        never,
        "an out-of-reach case is what an `ignored` row is, and nothing else is",
    );

    let pinned = status::read(parser::TIER).unwrap_or_else(|why| panic!("{why}"));
    if let Some(failure) =
        status::diff(&pinned, &run.rows, status::Scope::Whole).failure(parser::TIER)
    {
        panic!("{failure}");
    }
    if let Some(message) = parser::report::drift(&run) {
        panic!("{message}");
    }
}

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
fn the_out_of_reach_set_is_exactly_what_is_pinned() {
    let run = parser::score();
    assert_eq!(
        run.out_of_reach_rows(),
        parser::OUT_OF_REACH,
        "\nthe set of corpus cases NOTHING written in this repository can ever score has \
         moved.\n\
         Out of reach is a strong claim — not `hard`, but that no change under `src/` could \
         ever score it: an input no Rust `&str` can hold, or a case upstream recorded no output \
         for. A failure that is merely hard belongs in the score, and a case whose recording is \
         merely not BigQuery's answer belongs in bigquery_overrides.txt, where it still has an \
         expectation to meet.\n\
         Growth here is the dangerous direction, the mirror image of a passing row where growth \
         is free: these cases leave the denominator the port is measured against, so a row that \
         JOINED needs a reason in the commit message. A row that LEFT needs nothing — that is \
         someone having found a way to score it.\n\
         A row's `key` is a case key, except where a file yields no cases at all because its \
         bytes are not UTF-8 — there is then no case to key on, so `key` is the file name and \
         `cases` is recovered from the file's lossy text.\n\
         This is NOT a skip list: every case below is still counted, still carries an `ignored` \
         row in data/parser/cases.txt saying which of the two it is, and is still part of the \
         whole-corpus figure under the headline.",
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Spent,
    Reprobe,
}

#[test]
fn bigquery_verified_ledger_is_evidence() {
    let run = parser::score();
    let all: BTreeSet<String> = run.cases.iter().map(Case::key).collect();
    let askable: BTreeSet<String> = run
        .cases
        .iter()
        .filter(|case| parser::expectations::askable_by_dry_run(case))
        .map(Case::key)
        .collect();
    assert!(
        askable.len() < all.len(),
        "no corpus case is withheld from the verifier, so the mode filter is measuring nothing",
    );

    let sql: BTreeMap<String, &str> = run
        .cases
        .iter()
        .map(|case| (case.key(), case.sql.as_str()))
        .collect();

    let mut defects: Vec<String> = Vec::new();
    let mut blocking = 0;
    let mut keep: BTreeSet<String> = BTreeSet::new();
    let mut spent: BTreeMap<String, String> = BTreeMap::new();
    for row in parser::expectations::read_verified_rows() {
        let mut mine: Vec<(Fault, String)> = Vec::new();
        match parser::expectations::verdict_supported_by(&row.evidence, sql.get(&row.key).copied())
        {
            Err(why) => mine.push((Fault::Reprobe, format!("unreadable evidence: {why}"))),
            Ok(supported) if supported != row.verdict => mine.push((
                Fault::Reprobe,
                format!(
                    "verdict {:?} does not follow from its evidence, which supports {:?}",
                    row.verdict, supported,
                ),
            )),
            Ok(_) => {}
        }
        if row.verdict.starts_with("ERROR: ")
            && let Some(marker) = parser::expectations::NON_LANGUAGE_REPLIES
                .iter()
                .find(|m| row.verdict.contains(**m))
        {
            mine.push((
                Fault::Reprobe,
                format!(
                    "verdict is an account-level reply ({marker:?}), not an answer about the \
                     language — re-probe this key",
                ),
            ));
        }
        if !all.contains(&row.key) {
            mine.push((
                Fault::Spent,
                "no corpus case has this key: the corpus moved and the row is about nothing".into(),
            ));
        } else if !askable.contains(&row.key) {
            mine.push((
                Fault::Spent,
                "a dry run cannot be asked this case's question (mode=expression / mode=type, or \
                 parse_multiple, whose script root is not the resumable root the case is run \
                 under), so this answer is about something else"
                    .into(),
            ));
        }
        if !run.overrides.contains_key(&row.key) {
            mine.push((
                Fault::Spent,
                "no override reads this row: it is spent, and nothing checks it".into(),
            ));
        }

        blocking += mine.iter().filter(|(k, _)| *k == Fault::Reprobe).count();
        for (_, what) in &mine {
            defects.push(format!("  {what}\n    key: {}", row.key));
        }
        if mine.iter().all(|(kind, _)| *kind == Fault::Spent) && !mine.is_empty() {
            let reasons: Vec<&str> = mine.iter().map(|(_, what)| what.as_str()).collect();
            spent.insert(row.key, reasons.join("; "));
        } else {
            keep.insert(row.key);
        }
    }

    if std::env::var("PARSER_GOLDEN_PRUNE_VERIFIED").is_ok() {
        parser::expectations::prune_verified(&keep, &spent);
        assert!(
            blocking == 0,
            "{blocking} row(s) in {} were left in place: a row whose verdict does not follow from \
             its evidence, or whose verdict is an account-level reply, is not spent — it has to go \
             back to the service. Re-probe it with a bare `<key>\\t<sql>` line through \
             compliance/scripts/verify_with_bigquery.py.\n{}",
            parser::expectations::VERIFIED_PATH,
            defects.join("\n"),
        );
        return;
    }
    assert!(
        defects.is_empty(),
        "{} defect(s) in {}:\n{}\n\n\
         Add a row only through the verifier: \
         PARSER_GOLDEN_VERIFY_SQL=<path> cargo run -p bigquerysql-compliance, then \
         compliance/scripts/verify_with_bigquery.py <path>, then \
         cargo run -p bigquerysql-compliance -- --update.\n\
         Drop spent rows with PARSER_GOLDEN_PRUNE_VERIFIED=1 cargo test -p bigquerysql-compliance \
         --test status bigquery_verified_ledger_is_evidence, and say in the commit message what \
         went and why (it prints every row it drops). A row that is not merely spent it will not \
         drop.",
        defects.len(),
        parser::expectations::VERIFIED_PATH,
        defects.join("\n"),
    );
}

#[test]
fn the_overrides_header_is_the_one_its_generator_writes() {
    assert_eq!(
        parser::expectations::read_overrides_header(),
        parser::expectations::OVERRIDES_HEADER,
        "the committed header of {} differs from OVERRIDES_HEADER. Regenerate with \
         `{}`; only the source constant is edited.",
        parser::expectations::OVERRIDES_PATH,
        parser::TIER.update_command,
    );
    assert!(
        parser::expectations::OVERRIDES_HEADER.contains(parser::TIER.update_command),
        "OVERRIDES_HEADER must name the command that writes the file",
    );
}

#[test]
fn the_tree_ledger_is_evidence() {
    let run = parser::score();
    let by_key: BTreeMap<String, &Case> = run.cases.iter().map(|c| (c.key(), c)).collect();

    let want = parser::expectations::googlesql_frontend_request();
    let mut defects: Vec<String> = Vec::new();
    let rows = parser::expectations::read_upstream_trees();
    match parser::expectations::read_request_header() {
        Some(header) if header == want => {}
        Some(header) => defects.push(format!(
            "  the committed `{}` line is not the question being asked now.\n{}    \
             Every row below was recorded under the committed spec, so they are answers about a \
             feature set `src/feature.rs` no longer describes. Re-record them:\n    \
             PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance, then \
             compliance/scripts/ask_googlesql_frontend.py <path>, then \
             cargo run -p bigquerysql-compliance -- --update.",
            parser::expectations::REQUEST_HEADER.trim_end(),
            parser::report::spec_difference(&header, &want),
        )),
        None if !rows.is_empty() => defects.push(format!(
            "  the file has rows but no `{}` line, so nothing records what question they answer",
            parser::expectations::REQUEST_HEADER.trim_end(),
        )),
        None => {}
    }

    for row in &rows {
        let mut mine: Vec<String> = Vec::new();
        match by_key.get(&row.key) {
            None => mine.push(
                "no corpus case has this key: the corpus moved and the row is about nothing".into(),
            ),
            Some(case) => {
                let root = parser::expectations::parse_root(case).name();
                if row.root != root {
                    mine.push(format!(
                        "recorded under {:?} where this case's root is {root}",
                        row.root,
                    ));
                }
                match parser::applicability::needs_override(case) {
                    None => mine.push(
                        "this case needs no override any more, so nothing here wants a tree from \
                         googlesql-frontend"
                            .into(),
                    ),
                    Some(cause) if !cause.googlesql_frontend_can_be_asked() => mine.push(format!(
                        "the case is excused as `{}`, the one axis of the corpus's configuration \
                         `LanguageOptionsProto` carries no field for — its answer would be about \
                         another configuration",
                        cause.bucket(),
                    )),
                    Some(_) => {}
                }
            }
        }
        if row.tree.is_empty() || row.tree.starts_with("ERROR") {
            mine.push("the row is not a tree".into());
        } else if row.tree.contains("] [") {
            mine.push(
                "the row carries ` [snippet]` text, which googlesql-frontend's dumper never \
                 prints — it was not produced by googlesql-frontend"
                    .into(),
            );
        }
        if !run.tree_ledger_read.contains(&row.key) {
            mine.push("no override consulted this row: it is spent, and nothing checks it".into());
        }
        for what in mine {
            defects.push(format!("  {what}\n    key: {}", row.key));
        }
    }

    assert!(
        defects.is_empty(),
        "{} defect(s) in {}:\n{}\n\n\
         Add or re-record rows only through the tool: \
         PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance, then \
         compliance/scripts/ask_googlesql_frontend.py <path>, then \
         cargo run -p bigquerysql-compliance -- --update. \
         A spent row is deleted by removing its line — googlesql-frontend is local and free, so \
         nothing is lost that a re-run cannot recreate.",
        defects.len(),
        parser::expectations::TREE_LEDGER_PATH,
        defects.join("\n"),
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
fn committed_analyzer_rows_match_a_full_run() {
    let run = analyzer::score();
    assert_eq!(
        run.counts().passing + run.breakdown.values().sum::<usize>(),
        run.total(),
        "every case must be passing or counted under exactly one reason",
    );
    assert_eq!(
        run.counts().total,
        run.total(),
        "the pinned rows must cover exactly the cases the report counts",
    );
    assert_eq!(
        run.counts().overrides,
        run.override_buckets.values().sum::<usize>(),
        "every `passing(override)` row is a case judged against BigQuery's own answer, and the \
         report's breakdown of why must count the same cases the file marks",
    );

    let pinned = status::read(analyzer::TIER).unwrap_or_else(|why| panic!("{why}"));
    if let Some(failure) =
        status::diff(&pinned, &run.rows, status::Scope::Whole).failure(analyzer::TIER)
    {
        panic!("{failure}");
    }
}

#[test]
fn the_committed_analyzer_file_is_populated_and_well_formed() {
    let pinned = status::read(analyzer::TIER).unwrap_or_else(|why| panic!("{why}"));
    let counts = status::counts(&pinned);
    assert!(counts.total > 15_000, "{counts:?}");
    assert_eq!(
        counts.passing + counts.failing + counts.ignored,
        counts.total
    );
    assert!(counts.passing > 0 && counts.failing > 0, "{counts:?}");
    assert!(
        counts.overrides > 0,
        "no `passing(override)` row is left, so nothing exercises the substitution this tier is \
         built around: {counts:?}",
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
