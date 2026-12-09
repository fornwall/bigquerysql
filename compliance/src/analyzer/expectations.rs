use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::analyzer::corpus::{Case, Expected, Mode, escape_one_line};
use crate::analyzer::outcome::{Evaluation, Reason};
use crate::harness::ledger::{self, Verified};

pub const SYNTAX_ERROR_PREFIX: &str = "ERROR: Syntax error:";

pub const SYNTAX_VERIFIED_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/analyzer/bigquery_syntax_verified.txt"
);

#[derive(Debug, Default)]
pub struct SyntaxVerdicts {
    pub in_force: BTreeMap<String, String>,
    pub accepted_by_bigquery: BTreeSet<String>,
}

pub fn recording_allows_syntax_evidence(recorded: &str) -> bool {
    recorded.starts_with(SYNTAX_ERROR_PREFIX)
}

fn is_a_syntax_override_candidate(case: &Case, evaluation: &Evaluation) -> bool {
    matches!(
        evaluation.reason,
        Some(Reason::WrongError | Reason::WrongErrorMessage | Reason::WrongErrorPosition)
    ) && case.mode == Mode::Statement
        && matches!(&case.expected, Some(Expected::Error { line, .. })
            if recording_allows_syntax_evidence(line))
        && evaluation.actual.starts_with(SYNTAX_ERROR_PREFIX)
}

pub fn read_syntax_verified() -> BTreeMap<String, Verified> {
    ledger::verdicts(Path::new(SYNTAX_VERIFIED_PATH))
}

pub fn read_syntax_verified_rows() -> Vec<ledger::Row> {
    ledger::read_rows(Path::new(SYNTAX_VERIFIED_PATH))
}

/// The syntax error `case` records, when a dry-run `verdict` can be compared
/// with it. A dry run parses one statement and yields no tree, so only a
/// statement recorded as a syntax error can be, and only against a verdict
/// that is not an error raised after parsing.
pub fn comparable_recording<'a>(case: &'a Case, verdict: &str) -> Result<&'a str, String> {
    let Some(Expected::Error { line: recorded, .. }) = &case.expected else {
        return Err("the case's recording is a tree, which a dry run cannot give".into());
    };
    if !recording_allows_syntax_evidence(recorded) {
        return Err(
            "the case's recording is not a syntax error, so a dry run's parser verdict says \
             nothing about it"
                .into(),
        );
    }
    if case.mode != Mode::Statement {
        return Err(format!(
            "the case is analyzed under {:?}, while a dry run parses a statement",
            case.mode,
        ));
    }
    if verdict.starts_with("ERROR: ") && !verdict.starts_with(SYNTAX_ERROR_PREFIX) {
        return Err(
            "BigQuery's error is not a syntax error, so it was raised after parsing".into(),
        );
    }
    Ok(recorded)
}

/// The verdicts to score against: a BigQuery syntax error that differs from
/// the recording replaces it, and an acceptance is reported. A row that
/// cannot be compared is left out, for `analyzer::evidence` to report.
pub fn build_syntax_verdicts(
    cases: &[Case],
    verified: &BTreeMap<String, Verified>,
) -> SyntaxVerdicts {
    let by_key: BTreeMap<String, &Case> = cases.iter().map(|c| (c.key(), c)).collect();
    let mut out = SyntaxVerdicts::default();
    for (key, answer) in verified {
        let verdict = match answer {
            Verified::Accepts => "ACCEPTS",
            Verified::Rejects(line) => line,
        };
        let Some(Ok(recorded)) = by_key
            .get(key)
            .map(|case| comparable_recording(case, verdict))
        else {
            continue;
        };
        match answer {
            Verified::Rejects(line) if line == recorded => {}
            Verified::Rejects(line) => {
                out.in_force.insert(key.clone(), line.clone());
            }
            Verified::Accepts => {
                out.accepted_by_bigquery.insert(key.clone());
            }
        }
    }
    out
}

pub fn write_verify_sql(run: &crate::analyzer::Run, out_path: &str) {
    let mut contents = String::new();
    let mut count = 0;
    for case in &run.cases {
        let key = case.key();
        if run.syntax_verified.contains_key(&key) {
            continue;
        }
        let Some(evaluation) = run.evaluations.get(&key) else {
            continue;
        };
        if !is_a_syntax_override_candidate(case, evaluation) {
            continue;
        }
        contents.push_str(&format!("{key}\t{}\n", escape_one_line(&case.sql)));
        count += 1;
    }
    std::fs::write(out_path, contents).expect("write verifier input");
    eprintln!("ANALYZER_GOLDEN_VERIFY_SQL: wrote {count} unasked case(s) to {out_path}");
}

#[cfg(test)]
fn syntax_case(file: &str, sql: &str, recorded: Expected, mode: Mode) -> Case {
    Case {
        mode,
        ..Case::statement(file, sql, Some(recorded))
    }
}

#[cfg(test)]
fn why_not_comparable(
    file: &str,
    sql: &str,
    recorded: Expected,
    mode: Mode,
    rejects: &str,
) -> String {
    let case = syntax_case(file, sql, recorded, mode);
    let ledger = BTreeMap::from([(case.key(), Verified::Rejects(rejects.to_string()))]);
    assert!(
        build_syntax_verdicts(std::slice::from_ref(&case), &ledger)
            .in_force
            .is_empty(),
        "a verdict that cannot be compared with the recording must not replace it",
    );
    comparable_recording(&case, rejects).expect_err("the verdict is not comparable")
}

#[test]
fn a_verdict_that_restates_upstreams_recording_writes_no_row() {
    let recorded = "ERROR: Syntax error: Expected \")\" but got keyword AS [at 2:17]";
    let case = syntax_case(
        "a.test",
        "select (5).cast(as int64)",
        Expected::error(recorded),
        Mode::Statement,
    );
    let cases = vec![case.clone()];

    let agrees = BTreeMap::from([(case.key(), Verified::Rejects(recorded.to_string()))]);
    assert!(
        build_syntax_verdicts(&cases, &agrees).in_force.is_empty(),
        "a verdict that restates upstream's own recording would excuse a failure that is \
         ours, so it must never reach the scoring path",
    );

    let differs = "ERROR: Syntax error: Unexpected keyword AS [at 2:17]";
    let disagrees = BTreeMap::from([(case.key(), Verified::Rejects(differs.to_string()))]);
    let built = build_syntax_verdicts(&cases, &disagrees);
    assert_eq!(
        built.in_force.get(&case.key()).map(String::as_str),
        Some(differs)
    );
    assert!(built.accepted_by_bigquery.is_empty());
}

#[test]
fn an_accepting_verdict_is_news_not_an_expectation() {
    let case = syntax_case(
        "a.test",
        "select 1",
        Expected::error("ERROR: Syntax error: Unexpected end of statement [at 1:9]"),
        Mode::Statement,
    );
    let ledger = BTreeMap::from([(case.key(), Verified::Accepts)]);
    let built = build_syntax_verdicts(std::slice::from_ref(&case), &ledger);
    assert!(
        built.in_force.is_empty(),
        "BigQuery accepting the input makes its expectation a resolved tree, which a dry run \
         cannot yield — so nothing may be put in force, and the case keeps failing against \
         upstream's recording",
    );
    assert!(built.accepted_by_bigquery.contains(&case.key()));
}

#[test]
fn a_ledger_verdict_for_a_recorded_tree_is_not_compared() {
    let why = why_not_comparable(
        "a.test",
        "select 1",
        Expected::Tree("QueryStmt".to_string()),
        Mode::Statement,
        "ERROR: Syntax error: x [at 1:1]",
    );
    assert!(why.contains("recording is a tree"), "{why}");
}

#[test]
fn a_ledger_verdict_for_a_type_root_case_is_not_compared() {
    let why = why_not_comparable(
        "standalone_type.test",
        "string with bad suffix\n",
        Expected::error("ERROR: Syntax error: Expected end of input but got keyword WITH [at 1:8]"),
        Mode::Type,
        "ERROR: Syntax error: Unexpected identifier \"string\" [at 1:1]",
    );
    assert!(why.contains("while a dry run parses a statement"), "{why}");
}

#[test]
fn a_delete_using_resolver_gate_takes_no_syntax_evidence() {
    // BigQuery parses DELETE ... USING and refuses it during analysis (measured 2026-12-05).
    let why = why_not_comparable(
        "a.test",
        "DELETE SimpleTypes USING KeyValue WHERE true\n",
        Expected::error("ERROR: DELETE with USING clause is not supported [at 1:20]"),
        Mode::Statement,
        "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]",
    );
    assert!(why.contains("recording is not a syntax error"), "{why}");
}

#[test]
fn a_ledger_verdict_for_a_recorded_analysis_error_is_not_compared() {
    let why = why_not_comparable(
        "a.test",
        "select cast(1 as int32)",
        Expected::error("ERROR: Type not found: int32 [at 1:20]"),
        Mode::Statement,
        "ERROR: Syntax error: x [at 1:1]",
    );
    assert!(why.contains("recording is not a syntax error"), "{why}");
}

#[test]
fn a_post_parse_rejection_is_not_a_parser_answer() {
    let why = why_not_comparable(
        "a.test",
        "select 1 from t",
        Expected::error("ERROR: Syntax error: Unexpected keyword FROM [at 1:10]"),
        Mode::Statement,
        "ERROR: Not found: Dataset bigquerytest-503519:t",
    );
    assert!(why.contains("raised after parsing"), "{why}");
}

#[test]
fn a_ledger_verdict_for_a_vanished_case_is_left_out() {
    let ledger = BTreeMap::from([(
        "gone.test :: select 1\\n".to_string(),
        Verified::Rejects("ERROR: Syntax error: x [at 1:1]".to_string()),
    )]);
    let built = build_syntax_verdicts(&[], &ledger);
    assert!(built.in_force.is_empty() && built.accepted_by_bigquery.is_empty());
}
