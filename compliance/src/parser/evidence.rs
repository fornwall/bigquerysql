//! Checks the parser tier's evidence files against a run: every row of
//! `bigquery_verified.txt` and `upstream_trees.txt` must name a corpus case
//! its source can answer for, hold what that source produced, and be used by
//! an override.

use std::collections::BTreeMap;

use crate::evidence::{RowProblems, dry_run_problems, listing};
use crate::parser::Run;
use crate::parser::applicability::needs_override;
use crate::parser::corpus::Case;
use crate::parser::expectations::{self, REQUEST_HEADER, TREE_LEDGER_PATH, VERIFIED_PATH};

fn verified_problems(run: &Run, by_key: &BTreeMap<String, &Case>) -> Vec<RowProblems> {
    let problems = expectations::read_verified_rows().into_iter().map(|row| {
        let case = by_key.get(&row.key);
        let mut problems = RowProblems::new(&row.key);
        problems.wrong = dry_run_problems(&row, case.map(|case| case.sql.as_str()));
        if case.is_none() {
            problems.unused.push("no corpus case has this key".into());
        } else if !case.is_some_and(|case| expectations::askable_by_dry_run(case)) {
            problems.unused.push(
                "a dry run cannot test this case, which is parsed as an expression, a type or \
                 with parse_multiple"
                    .into(),
            );
        }
        if !run.overrides.contains_key(&row.key) {
            problems.unused.push("no override uses this row".into());
        }
        problems
    });
    problems.filter(RowProblems::any).collect()
}

fn tree_problems(run: &Run, by_key: &BTreeMap<String, &Case>) -> Vec<RowProblems> {
    let problems = expectations::read_upstream_trees().into_iter().map(|row| {
        let mut problems = RowProblems::new(&row.key);
        let case = by_key.get(&row.key);
        let root = case.map(|case| expectations::parse_root(case).name());
        if let Some(root) = root.filter(|root| *root != row.root) {
            let wrong = format!("recorded under {:?}, not the case's root {root}", row.root);
            problems.wrong.push(wrong);
        }
        let cause = case.and_then(|case| needs_override(case));
        if let Some(cause) = cause.filter(|cause| !cause.googlesql_frontend_can_be_asked()) {
            let text = cause.text;
            problems
                .wrong
                .push(format!("googlesql-frontend cannot be asked under `{text}`"));
        }
        if row.tree.is_empty() || row.tree.starts_with("ERROR") {
            problems.wrong.push("the row is not a tree".into());
        } else if row.tree.contains("] [") {
            problems.wrong.push(
                "the row carries ` [snippet]` text, which googlesql-frontend never prints".into(),
            );
        }
        if !run
            .overrides
            .get(&row.key)
            .is_some_and(|entry| entry.reads_upstream_tree)
        {
            problems.unused.push("no override uses this row".into());
        }
        problems
    });
    problems.filter(RowProblems::any).collect()
}

fn by_key(run: &Run) -> BTreeMap<String, &Case> {
    run.cases.iter().map(|case| (case.key(), case)).collect()
}

/// Describes every problem in the parser tier's evidence files, or returns
/// `None` when there is none.
pub fn failure(run: &Run) -> Option<String> {
    let mut sections = Vec::new();
    let by_key = by_key(run);
    let verified = verified_problems(run, &by_key);
    if !verified.is_empty() {
        sections.push(format!(
            "{} row(s) of {VERIFIED_PATH} have problems:\n{}\n\
             Add rows only through the verifier: \
             PARSER_GOLDEN_VERIFY_SQL=<path> cargo run -p bigquerysql-compliance, then \
             compliance/scripts/verify_with_bigquery.py <path>, then {}.\n\
             Remove rows that are no longer needed with PARSER_GOLDEN_PRUNE_VERIFIED=1 cargo run \
             -p bigquerysql-compliance, and list the removed rows it prints in the commit \
             message. Ask BigQuery again for a row whose answer is wrong by giving the verifier a \
             `<key>\\t<sql>` line.\n",
            verified.len(),
            listing(&verified),
            crate::UPDATE_COMMAND,
        ));
    }

    let request = expectations::googlesql_frontend_request();
    let recorded = expectations::read_request_header().unwrap_or_default();
    let trees = tree_problems(run, &by_key);
    if recorded != request || !trees.is_empty() {
        sections.push(format!(
            "{TREE_LEDGER_PATH} does not hold what googlesql-frontend answers for these cases \
             now.\n{REQUEST_HEADER}{recorded}\n{REQUEST_HEADER}{request}   <- the request \
             BigQuery's features give\n{}\
             Record trees with PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance, \
             then compliance/scripts/ask_googlesql_frontend.py <path>, then {}. Delete the file \
             first if the request changed, and the line of a row that is no longer needed.\n",
            listing(&trees),
            crate::UPDATE_COMMAND,
        ));
    }

    (!sections.is_empty()).then(|| sections.join("\n"))
}

/// Removes the rows of `bigquery_verified.txt` that are no longer needed, and
/// lists each removed row with why it went. A row whose answer is wrong stays,
/// for [`failure`] to report.
pub fn prune_unused_verified(run: &Run) -> String {
    let unused: BTreeMap<String, String> = verified_problems(run, &by_key(run))
        .into_iter()
        .filter(|row| row.wrong.is_empty())
        .map(|row| (row.key, row.unused.join("; ")))
        .collect();

    let contents = std::fs::read_to_string(VERIFIED_PATH)
        .unwrap_or_else(|e| panic!("cannot read {VERIFIED_PATH}: {e}"));
    let mut kept = String::new();
    let mut removed = String::new();
    for line in contents.split_inclusive('\n') {
        let key = line.split('\t').next().unwrap_or_default();
        match unused.get(key) {
            Some(why) => removed.push_str(&format!("  - {key}\n      {why}\n")),
            None => kept.push_str(line),
        }
    }
    crate::harness::atomic_write::write(VERIFIED_PATH, kept)
        .unwrap_or_else(|e| panic!("cannot write {VERIFIED_PATH}: {e}"));
    format!(
        "PARSER_GOLDEN_PRUNE_VERIFIED: removed {} row(s) from {VERIFIED_PATH}:\n{removed}",
        unused.len(),
    )
}
