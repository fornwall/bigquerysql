//! Scores the parser on the corpus GoogleSQL's parser tests record.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::corpus::format::escape_one_line;
use crate::harness::outcome::{self as shared, Evaluations, Kind};
use crate::harness::{ledger, status};

pub mod corpus;
pub mod outcome;

use corpus::{Case, Expected, Root};

pub const TIER: status::Tier = status::Tier {
    name: "parser",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/parser"),
    update_command: crate::UPDATE_COMMAND,
};

pub const TESTDATA: &str = "googlesql/parser/testdata";

/// What BigQuery answers for cases whose recording it contradicts: `ACCEPTS` or an error.
const VERIFIED_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/data/parser/bigquery_verified.txt"
);

pub const ACCEPTS: &str = "ACCEPTS";

pub fn testdata_dir() -> PathBuf {
    crate::corpus::testdata_dir(TESTDATA).unwrap_or_else(|why| panic!("{why}"))
}

/// BigQuery's answers by case key.
pub fn verified() -> BTreeMap<String, String> {
    let rows = ledger::read_rows(Path::new(VERIFIED_PATH));
    rows.into_iter().map(|row| (row.key, row.verdict)).collect()
}

#[derive(Debug)]
pub struct Run {
    pub cases: Vec<Case>,
    pub evaluations: Evaluations,
}

pub fn score() -> Run {
    let cases = corpus::read(&testdata_dir());
    let verified = verified();
    let evaluate = |case: &Case| {
        let key = case.key();
        let evaluation = match verified.get(&key) {
            // BigQuery's answer has no tree, so a recorded one stays.
            Some(answer)
                if answer != ACCEPTS || !matches!(case.expected, Some(Expected::Tree(_))) =>
            {
                outcome::evaluate_against_bigquery(case, answer)
            }
            _ => outcome::evaluate(case),
        };
        (key, evaluation)
    };
    let evaluations = cases.iter().map(evaluate).collect();
    Run { cases, evaluations }
}

impl Run {
    pub fn rows(&self) -> status::Rows {
        shared::rows(&self.evaluations)
    }

    /// Writes the failing cases that BigQuery was not asked about, for `verify_with_bigquery.py`.
    pub fn write_unverified(&self, path: &str) {
        let verified = verified();
        let is_unverified = |case: &&Case| {
            let key = case.key();
            self.evaluations[&key].kind() == Some(Kind::Library)
                && matches!(case.config.root(), Root::Statement | Root::Script)
                && !verified.contains_key(&key)
        };
        let row = |case: &Case| format!("{}\t{}\n", case.key(), escape_one_line(&case.sql));
        let rows: String = self.cases.iter().filter(is_unverified).map(row).collect();
        std::fs::write(path, rows).expect("write the verifier's input");
    }
}
