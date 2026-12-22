//! Scores the analyzer on the corpus GoogleSQL's analyzer tests record.

use std::path::PathBuf;

use crate::harness::outcome::Evaluations;
use crate::harness::{outcome as shared, status};

pub mod corpus;
pub mod outcome;
pub mod overrides;
mod pacific_time;
pub mod report;

use corpus::Case;

pub const TIER: status::Tier = status::Tier {
    name: "analyzer",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/analyzer"),
    update_command: crate::UPDATE_COMMAND,
};

pub const TESTDATA: &str = "googlesql/analyzer/testdata";

pub fn testdata_dir() -> PathBuf {
    crate::corpus::testdata_dir(TESTDATA).unwrap_or_else(|why| panic!("{why}"))
}

#[derive(Debug)]
pub struct Run {
    pub cases: Vec<Case>,
    pub evaluations: Evaluations,
}

pub fn score() -> Run {
    let cases = corpus::read(&testdata_dir());
    let catalog = crate::reference::catalog::sample_catalog();
    let evaluate = |case: &Case| (case.key(), outcome::evaluate(case, &catalog));
    let evaluations = cases.iter().map(evaluate).collect();
    Run { cases, evaluations }
}

impl Run {
    pub fn rows(&self) -> status::Rows {
        shared::rows(&self.evaluations)
    }
}
