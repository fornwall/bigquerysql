use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::analyzer::corpus::{Case, Expected, Mode, escape_one_line};
use crate::analyzer::outcome::{Evaluation, Reason};
use crate::harness::ledger::Verified;

fn path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}

pub const SYNTAX_ERROR_PREFIX: &str = "ERROR: Syntax error:";

pub const SYNTAX_VERIFIED_PATH: &str = "data/analyzer/bigquery_syntax_verified.txt";

#[derive(Debug, Default)]
pub struct SyntaxVerdicts {
    pub in_force: BTreeMap<String, String>,
    pub accepted_by_bigquery: BTreeSet<String>,
}

pub fn recording_allows_syntax_evidence(recorded: &str) -> bool {
    let (message, _) = crate::analyzer::corpus::split_position(recorded);
    recorded.starts_with(SYNTAX_ERROR_PREFIX)
        || matches!(
            message.as_str(),
            "ERROR: DELETE with USING clause is not supported"
                | "ERROR: Nested DELETE statement does not support USING clause"
        )
}

pub fn is_a_syntax_override_candidate(case: &Case, evaluation: &Evaluation) -> bool {
    matches!(
        evaluation.reason,
        Some(Reason::WrongError | Reason::WrongErrorMessage | Reason::WrongErrorPosition)
    ) && case.mode == Mode::Statement
        && matches!(&case.expected, Some(Expected::Error { line, .. })
            if recording_allows_syntax_evidence(line))
        && evaluation.actual.starts_with(SYNTAX_ERROR_PREFIX)
}

pub fn read_syntax_verified() -> BTreeMap<String, Verified> {
    crate::harness::ledger::verdicts(&path(SYNTAX_VERIFIED_PATH))
}

pub fn build_syntax_verdicts(
    cases: &[Case],
    verified: &BTreeMap<String, Verified>,
) -> SyntaxVerdicts {
    let by_key: BTreeMap<String, &Case> = cases.iter().map(|c| (c.key(), c)).collect();
    let mut out = SyntaxVerdicts::default();
    for (key, answer) in verified {
        let Some(case) = by_key.get(key) else {
            panic!(
                "{SYNTAX_VERIFIED_PATH} holds a verdict for a case the corpus no longer has:\n  \
                 {key}\nA stale row asserts nothing and hides that the question went unasked. \
                 Delete it and re-export.",
            );
        };
        let Some(Expected::Error { line: recorded, .. }) = &case.expected else {
            panic!(
                "{SYNTAX_VERIFIED_PATH} holds a verdict for a case whose recording is a TREE:\n  \
                 {key}\nThis file may carry syntax errors and nothing else, because a dry \
                 run yields no tree.",
            );
        };
        assert!(
            recording_allows_syntax_evidence(recorded),
            "{SYNTAX_VERIFIED_PATH} holds a verdict for a case recorded as a non-syntax \
             error:\n  {key}\nOnly syntax errors and the DELETE USING resolver gates may be \
             compared against this ledger. DELETE USING has measured parser rejections \
             that precede catalog lookup.",
        );
        assert!(
            case.mode == Mode::Statement,
            "{SYNTAX_VERIFIED_PATH} holds a verdict for a case recorded under {:?}, not the \
             statement root:\n  {key}\nA dry run parses a statement, so its reply answers a \
             different question.",
            case.mode,
        );
        match answer {
            Verified::Rejects(line) if line == recorded => continue,
            Verified::Rejects(line) => {
                assert!(
                    line.starts_with(SYNTAX_ERROR_PREFIX),
                    "the service rejected {key} with something that is not a syntax error:\n  \
                     {line}\nThat is a post-parse rejection recorded as a parser answer.",
                );
                out.in_force.insert(key.clone(), line.clone());
            }
            Verified::Accepts => {
                assert!(
                    recorded.starts_with(SYNTAX_ERROR_PREFIX),
                    "parser acceptance cannot replace a recorded resolver error: {key}",
                );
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
        file: file.to_string(),
        sql: sql.to_string(),
        substitution: None,
        occurrence: 1,
        mode,
        config: crate::analyzer::corpus::Config::default(),
        expected: Some(recorded),
        recorded_group: true,
    }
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
#[should_panic(expected = "whose recording is a TREE")]
fn a_ledger_verdict_for_a_recorded_tree_is_refused() {
    let case = syntax_case(
        "a.test",
        "select 1",
        Expected::Tree("QueryStmt".to_string()),
        Mode::Statement,
    );
    let ledger = BTreeMap::from([(
        case.key(),
        Verified::Rejects("ERROR: Syntax error: x [at 1:1]".to_string()),
    )]);
    build_syntax_verdicts(&[case], &ledger);
}

#[test]
#[should_panic(expected = "not the statement root")]
fn a_ledger_verdict_for_a_type_root_case_is_refused() {
    let case = syntax_case(
        "standalone_type.test",
        "string with bad suffix\n",
        Expected::error("ERROR: Syntax error: Expected end of input but got keyword WITH [at 1:8]"),
        Mode::Type,
    );
    let ledger = BTreeMap::from([(
        case.key(),
        Verified::Rejects("ERROR: Syntax error: Unexpected identifier \"string\" [at 1:1]".into()),
    )]);
    build_syntax_verdicts(&[case], &ledger);
}

#[test]
fn delete_using_resolver_gates_can_be_displaced_by_measured_syntax_errors() {
    for (sql, recorded, measured) in [
        (
            "DELETE SimpleTypes USING KeyValue WHERE true\n",
            "ERROR: DELETE with USING clause is not supported [at 1:20]",
            "ERROR: Syntax error: Expected end of input but got keyword USING [at 1:20]",
        ),
        (
            "UPDATE TestTable SET\n  (DELETE KitchenSink.repeated_int64_val USING KeyValue\n   WHERE true)\nWHERE true\n",
            "ERROR: Nested DELETE statement does not support USING clause [at 2:42]",
            "ERROR: Syntax error: Expected \")\" but got keyword USING [at 2:42]",
        ),
    ] {
        let case = syntax_case("a.test", sql, Expected::error(recorded), Mode::Statement);
        let ledger = BTreeMap::from([(case.key(), Verified::Rejects(measured.to_string()))]);
        let verdicts = build_syntax_verdicts(std::slice::from_ref(&case), &ledger);
        assert_eq!(
            verdicts.in_force.get(&case.key()).map(String::as_str),
            Some(measured)
        );
    }
}

#[test]
#[should_panic(expected = "parser acceptance cannot replace a recorded resolver error")]
fn parser_acceptance_cannot_establish_a_delete_using_resolver_answer() {
    let case = syntax_case(
        "a.test",
        "DELETE SimpleTypes USING KeyValue WHERE true\n",
        Expected::error("ERROR: DELETE with USING clause is not supported [at 1:20]"),
        Mode::Statement,
    );
    let ledger = BTreeMap::from([(case.key(), Verified::Accepts)]);
    build_syntax_verdicts(&[case], &ledger);
}

#[test]
#[should_panic(expected = "recorded as a non-syntax error")]
fn a_ledger_verdict_for_a_recorded_analysis_error_is_refused() {
    let case = syntax_case(
        "a.test",
        "select cast(1 as int32)",
        Expected::error("ERROR: Type not found: int32 [at 1:20]"),
        Mode::Statement,
    );
    let ledger = BTreeMap::from([(
        case.key(),
        Verified::Rejects("ERROR: Syntax error: x [at 1:1]".to_string()),
    )]);
    build_syntax_verdicts(&[case], &ledger);
}

#[test]
#[should_panic(expected = "with something that is not a syntax error")]
fn a_post_parse_rejection_is_not_a_parser_answer() {
    let case = syntax_case(
        "a.test",
        "select 1 from t",
        Expected::error("ERROR: Syntax error: Unexpected keyword FROM [at 1:10]"),
        Mode::Statement,
    );
    let ledger = BTreeMap::from([(
        case.key(),
        Verified::Rejects("ERROR: Not found: Dataset bigquerytest-503519:t".to_string()),
    )]);
    build_syntax_verdicts(&[case], &ledger);
}

#[test]
#[should_panic(expected = "a case the corpus no longer has")]
fn a_ledger_verdict_for_a_vanished_case_is_refused() {
    let ledger = BTreeMap::from([(
        "gone.test :: select 1\\n".to_string(),
        Verified::Rejects("ERROR: Syntax error: x [at 1:1]".to_string()),
    )]);
    build_syntax_verdicts(&[], &ledger);
}
