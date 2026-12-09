//! Checks the parser tier's evidence files against a run: every row of
//! `bigquery_verified.txt` and `upstream_trees.txt` must name a corpus case
//! its source can answer for, hold what that source produced, and be used by
//! an override.

use std::collections::{BTreeMap, BTreeSet};

use crate::harness::report::some_of;
use crate::parser::Run;
use crate::parser::corpus::Case;
use crate::parser::expectations::{
    self, NON_LANGUAGE_REPLIES, REQUEST_HEADER, TREE_LEDGER_PATH, VERIFIED_PATH,
};

/// The problems with one row of an evidence file.
#[derive(Default)]
struct RowProblems {
    key: String,
    /// Why the row's answer is wrong, so that its source has to be asked again.
    wrong: Vec<String>,
    /// Why the row is no longer needed, so that it can be removed.
    unused: Vec<String>,
}

impl RowProblems {
    fn new(key: &str) -> RowProblems {
        RowProblems {
            key: key.to_string(),
            ..RowProblems::default()
        }
    }

    fn any(&self) -> bool {
        !self.wrong.is_empty() || !self.unused.is_empty()
    }
}

fn verified_problems(run: &Run) -> Vec<RowProblems> {
    let sql: BTreeMap<String, &str> = run
        .cases
        .iter()
        .map(|case| (case.key(), case.sql.as_str()))
        .collect();
    let askable: BTreeSet<String> = run
        .cases
        .iter()
        .filter(|case| expectations::askable_by_dry_run(case))
        .map(Case::key)
        .collect();

    let mut out = Vec::new();
    for row in expectations::read_verified_rows() {
        let mut problems = RowProblems::new(&row.key);
        match expectations::verdict_supported_by(&row.evidence, sql.get(&row.key).copied()) {
            Err(why) => problems.wrong.push(format!("unreadable evidence: {why}")),
            Ok(supported) if supported != row.verdict => problems.wrong.push(format!(
                "the verdict {:?} does not follow from its evidence, which supports {supported:?}",
                row.verdict,
            )),
            Ok(_) => {}
        }
        if row.verdict.starts_with("ERROR: ")
            && let Some(marker) = NON_LANGUAGE_REPLIES
                .iter()
                .find(|marker| row.verdict.contains(**marker))
        {
            problems.wrong.push(format!(
                "the verdict is an account or service reply ({marker:?}), not an answer about \
                 the SQL"
            ));
        }
        if !sql.contains_key(&row.key) {
            problems.unused.push("no corpus case has this key".into());
        } else if !askable.contains(&row.key) {
            problems.unused.push(
                "a dry run cannot test this case, which is parsed as an expression, a type or \
                 with parse_multiple"
                    .into(),
            );
        }
        if !run.overrides.contains_key(&row.key) {
            problems.unused.push("no override uses this row".into());
        }
        if problems.any() {
            out.push(problems);
        }
    }
    out
}

fn tree_problems(run: &Run) -> Vec<RowProblems> {
    let by_key: BTreeMap<String, &Case> = run.cases.iter().map(|c| (c.key(), c)).collect();
    let mut out = Vec::new();
    for row in expectations::read_upstream_trees() {
        let mut problems = RowProblems::new(&row.key);
        match by_key.get(&row.key) {
            None => problems.unused.push("no corpus case has this key".into()),
            Some(case) => {
                let root = expectations::parse_root(case).name();
                if row.root != root {
                    problems.wrong.push(format!(
                        "recorded under {:?} where this case's root is {root}",
                        row.root,
                    ));
                }
                match crate::parser::applicability::needs_override(case) {
                    None => problems.unused.push(
                        "the case needs no override any more, so it needs no tree from \
                         googlesql-frontend"
                            .into(),
                    ),
                    Some(cause) if !cause.googlesql_frontend_can_be_asked() => {
                        problems.wrong.push(format!(
                            "the case is overridden as `{}`, a configuration googlesql-frontend's \
                             request cannot express",
                            cause.bucket(),
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        if row.tree.is_empty() || row.tree.starts_with("ERROR") {
            problems.wrong.push("the row is not a tree".into());
        } else if row.tree.contains("] [") {
            problems.wrong.push(
                "the row carries ` [snippet]` text, which googlesql-frontend never prints".into(),
            );
        }
        if !run.tree_ledger_read.contains(&row.key) {
            problems.unused.push("no override uses this row".into());
        }
        if problems.any() {
            out.push(problems);
        }
    }
    out
}

fn listing(rows: &[RowProblems]) -> String {
    let mut out = String::new();
    some_of(&mut out, rows, |out, row| {
        out.push_str(&format!("  {}\n", row.key));
        for what in row.wrong.iter().chain(&row.unused) {
            out.push_str(&format!("    {what}\n"));
        }
    });
    out
}

/// Describes every problem in the parser tier's evidence files, or returns
/// `None` when there is none.
pub fn failure(run: &Run) -> Option<String> {
    let mut sections = Vec::new();

    let verified = verified_problems(run);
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

    let rows = expectations::read_upstream_trees();
    let want = expectations::googlesql_frontend_request();
    match expectations::read_request_header() {
        Some(header) if header == want => {}
        Some(header) => sections.push(format!(
            "The `{}` line of {TREE_LEDGER_PATH} is not the request BigQuery's feature set \
             gives now:\n{}\
             Every row was recorded under the committed request. Record them again with \
             PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance, then \
             compliance/scripts/ask_googlesql_frontend.py <path>, then {}.\n",
            REQUEST_HEADER.trim_end(),
            crate::parser::report::spec_difference(&header, &want),
            crate::UPDATE_COMMAND,
        )),
        None if !rows.is_empty() => sections.push(format!(
            "{TREE_LEDGER_PATH} has rows but no `{}` line, so nothing records which request \
             they answer.\n",
            REQUEST_HEADER.trim_end(),
        )),
        None => {}
    }
    let trees = tree_problems(run);
    if !trees.is_empty() {
        sections.push(format!(
            "{} row(s) of {TREE_LEDGER_PATH} have problems:\n{}\n\
             Add or record rows again only through \
             PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance, then \
             compliance/scripts/ask_googlesql_frontend.py <path>, then {}. \
             Remove a row that is no longer needed by deleting its line: googlesql-frontend \
             runs locally, so a later run can record it again.\n",
            trees.len(),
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
    let unused: BTreeMap<String, String> = verified_problems(run)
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
