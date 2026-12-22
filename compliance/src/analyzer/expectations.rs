//! The syntax errors BigQuery reports for analyzer cases that record another.

use std::collections::BTreeMap;
use std::path::Path;

use crate::analyzer::Run;
use crate::analyzer::corpus::{Case, Expected, Mode, escape_one_line};
use crate::harness::ledger::{self, Verified};
use crate::harness::outcome::{Evaluation, Reason};

pub const SYNTAX_ERROR_PREFIX: &str = "ERROR: Syntax error:";

pub const SYNTAX_VERIFIED_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/analyzer/bigquery_syntax_verified.txt"
);

pub fn recording_allows_syntax_evidence(recorded: &str) -> bool {
    recorded.starts_with(SYNTAX_ERROR_PREFIX)
}

fn is_a_syntax_override_candidate(case: &Case, evaluation: &Evaluation) -> bool {
    matches!(
        evaluation.reason,
        Some(Reason::WrongError | Reason::WrongErrorMessage | Reason::WrongErrorPosition)
    ) && case.config.mode == Mode::Statement
        && matches!(&case.expected, Some(Expected::Error(line))
            if recording_allows_syntax_evidence(line))
        && evaluation.actual.starts_with(SYNTAX_ERROR_PREFIX)
}

pub fn read_syntax_verified_rows() -> Vec<ledger::Row> {
    ledger::read_rows(Path::new(SYNTAX_VERIFIED_PATH))
}

/// The syntax error `case` records, when a dry-run `verdict` can be compared
/// with it. A dry run parses one statement and yields no tree, so only a
/// statement recorded as a syntax error can be, and only against a verdict
/// that is not an error raised after parsing.
pub fn comparable_recording<'a>(case: &'a Case, verdict: &str) -> Result<&'a str, String> {
    let Some(Expected::Error(recorded)) = &case.expected else {
        return Err("the case's recording is a tree, which a dry run cannot give".into());
    };
    if !recording_allows_syntax_evidence(recorded) {
        return Err(
            "the case's recording is not a syntax error, so a dry run's parser verdict says \
             nothing about it"
                .into(),
        );
    }
    if case.config.mode != Mode::Statement {
        return Err(format!(
            "the case is analyzed under {:?}, while a dry run parses a statement",
            case.config.mode,
        ));
    }
    if verdict.starts_with("ERROR: ") && !verdict.starts_with(SYNTAX_ERROR_PREFIX) {
        return Err(
            "BigQuery's error is not a syntax error, so it was raised after parsing".into(),
        );
    }
    Ok(recorded)
}

/// The syntax errors BigQuery reports instead of the recorded ones, by case key.
pub fn bigquery_syntax_errors(cases: &[Case]) -> BTreeMap<String, String> {
    replacing_errors(cases, ledger::verdicts(Path::new(SYNTAX_VERIFIED_PATH)))
}

/// The errors among the `verified` answers that can be compared with a recording and differ from
/// it. `analyzer::evidence` reports a row that cannot be compared. BigQuery accepting an input
/// recorded as an error replaces nothing: a dry run yields no tree.
fn replacing_errors(
    cases: &[Case],
    verified: BTreeMap<String, Verified>,
) -> BTreeMap<String, String> {
    let by_key: BTreeMap<String, &Case> = cases.iter().map(|case| (case.key(), case)).collect();
    let replaces = |key: &String, error: &str| {
        let recorded = by_key
            .get(key)
            .map(|case| comparable_recording(case, error));
        matches!(recorded, Some(Ok(recorded)) if recorded != error)
    };
    verified
        .into_iter()
        .filter_map(|(key, answer)| match answer {
            Verified::Rejects(error) if replaces(&key, &error) => Some((key, error)),
            _ => None,
        })
        .collect()
}

/// Writes the cases that lack a verdict for `verify_syntax_with_bigquery.py`.
pub fn write_verify_sql(run: &Run, path: &str) {
    let asked = read_syntax_verified_rows();
    let candidate = |case: &&Case| {
        let key = case.key();
        is_a_syntax_override_candidate(case, &run.evaluations[&key])
            && !asked.iter().any(|row| row.key == key)
    };
    let row = |case: &Case| format!("{}\t{}\n", case.key(), escape_one_line(&case.sql));
    let rows: String = run.cases.iter().filter(candidate).map(row).collect();
    std::fs::write(path, rows).expect("write the verifier's input");
}

#[test]
fn a_verdict_replaces_only_a_different_syntax_error_of_a_statement() {
    use crate::analyzer::corpus::Config;
    use crate::corpus::format::read_cases;

    const RECORDED: &str = "ERROR: Syntax error: Expected \")\" but got keyword AS [at 2:17]";
    const OTHER: &str = "ERROR: Syntax error: Unexpected keyword AS [at 2:17]";
    let case = |recorded: &Expected, mode| {
        let mut case = read_cases::<Config>("a.test", "select 1").remove(0);
        case.expected = Some(recorded.clone());
        case.config.mode = mode;
        case
    };
    let replaced = |recorded: &Expected, mode, answer| {
        let case = case(recorded, mode);
        let verified = BTreeMap::from([(case.key(), answer)]);
        !replacing_errors(&[case], verified).is_empty()
    };
    let error = |line: &str| Expected::Error(line.to_owned());
    let rejects = |line: &str| Verified::Rejects(line.to_owned());
    let syntax_error = error(RECORDED);
    assert!(replaced(&syntax_error, Mode::Statement, rejects(OTHER)));
    // A verdict that restates the recording would excuse a failure that is ours.
    assert!(!replaced(&syntax_error, Mode::Statement, rejects(RECORDED)));
    assert!(!replaced(&syntax_error, Mode::Statement, Verified::Accepts));
    let gone = BTreeMap::from([("gone.test :: select 1\\n".to_owned(), rejects(OTHER))]);
    assert!(replacing_errors(&[], gone).is_empty());

    for (recorded, mode, verdict, why) in [
        (
            Expected::Tree("QueryStmt".to_owned()),
            Mode::Statement,
            OTHER,
            "recording is a tree",
        ),
        (
            syntax_error.clone(),
            Mode::Type,
            OTHER,
            "while a dry run parses a statement",
        ),
        // BigQuery parses DELETE ... USING and refuses it during analysis (measured 2026-12-05).
        (
            error("ERROR: DELETE with USING clause is not supported [at 1:20]"),
            Mode::Statement,
            "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]",
            "recording is not a syntax error",
        ),
        (
            error("ERROR: Type not found: int32 [at 1:20]"),
            Mode::Statement,
            OTHER,
            "recording is not a syntax error",
        ),
        (
            syntax_error,
            Mode::Statement,
            "ERROR: Not found: Dataset bigquerytest-503519:t",
            "raised after parsing",
        ),
    ] {
        assert!(!replaced(&recorded, mode, rejects(verdict)), "{why}");
        let case = case(&recorded, mode);
        let error = comparable_recording(&case, verdict).expect_err(why);
        assert!(error.contains(why), "{error}");
    }
}
