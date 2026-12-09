//! Checks the analyzer tier's evidence file, `bigquery_syntax_verified.txt`,
//! against the corpus: every row must name a case recorded as a statement's
//! syntax error, and hold the verdict its dry-run reply supports.

use std::collections::BTreeMap;

use crate::analyzer::Run;
use crate::analyzer::corpus::Case;
use crate::analyzer::expectations::{self, SYNTAX_VERIFIED_PATH};
use crate::evidence::{RowProblems, dry_run_problems, listing};

/// Describes every problem in the analyzer tier's evidence file, or returns
/// `None` when there is none.
pub fn failure(run: &Run) -> Option<String> {
    let by_key: BTreeMap<String, &Case> = run.cases.iter().map(|c| (c.key(), c)).collect();
    let mut rows = Vec::new();
    for row in expectations::read_syntax_verified_rows() {
        let case = by_key.get(&row.key).copied();
        let mut problems = RowProblems::new(&row.key);
        problems.wrong = dry_run_problems(&row, case.map(|case| case.sql.as_str()));
        match case {
            None => problems.unused.push("no corpus case has this key".into()),
            Some(case) => {
                if let Err(why) = expectations::comparable_recording(case, &row.verdict) {
                    problems.wrong.push(why);
                }
            }
        }
        if problems.any() {
            rows.push(problems);
        }
    }
    (!rows.is_empty()).then(|| {
        format!(
            "{} row(s) of {} have problems:\n{}\n\
             Add rows only through the verifier: \
             ANALYZER_GOLDEN_VERIFY_SQL=<path> cargo run -p bigquerysql-compliance, then \
             compliance/scripts/verify_syntax_with_bigquery.py <path>, then {}. Remove a row \
             that is no longer needed by deleting its line, and ask BigQuery again for a row \
             whose answer is wrong by giving the verifier a `<key>\\t<sql>` line.\n",
            rows.len(),
            SYNTAX_VERIFIED_PATH,
            listing(&rows),
            crate::UPDATE_COMMAND,
        )
    })
}
