//! Scores the parser on the corpus GoogleSQL's parser tests record.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::harness::outcome::{self as shared, Evaluation, Evaluations, Reason};
use crate::harness::status;

pub mod applicability;
pub mod corpus;
pub mod evidence;
pub mod expectations;
pub mod outcome;

use corpus::Case;
use expectations::Override;

pub const TIER: status::Tier = status::Tier {
    name: "parser",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/parser"),
    update_command: crate::UPDATE_COMMAND,
};

pub const TESTDATA: &str = "googlesql/parser/testdata";

pub fn testdata_dir() -> PathBuf {
    crate::corpus::testdata_dir(TESTDATA).unwrap_or_else(|why| panic!("{why}"))
}

/// How many cases are scored against BigQuery for each reason, which `cases.txt` does not record.
pub const OVERRIDE_CENSUS: &[(&str, usize)] = &[
    ("+ALLOW_SLASH_PATHS (BigQuery lacks)", 2),
    ("+ALLOW_SLASH_PATHS, +FOR_UPDATE (BigQuery lacks)", 26),
    (
        "+ALLOW_SLASH_PATHS, +FOR_UPDATE, +OPTIONS_FROM_STRUCT (BigQuery lacks)",
        1,
    ),
    ("+FOR_UPDATE (BigQuery lacks)", 37),
    ("+ORDERED_PRIMARY_KEYS (BigQuery lacks)", 5),
    (
        "+RUN_STATEMENT, +STATEMENT_WITH_PIPE_OPERATORS (BigQuery lacks)",
        9,
    ),
    ("+SPANNER_LEGACY_DDL (BigQuery lacks)", 22),
    ("+STATEMENT_WITH_PIPE_OPERATORS (BigQuery lacks)", 2),
    ("+TTL (BigQuery lacks)", 9),
    ("-ALLOW_CONSECUTIVE_ON (BigQuery has it)", 3),
    ("-ALLOW_DASHES_IN_TABLE_NAME (BigQuery has it)", 20),
    (
        "-CREATE_FUNCTION_LANGUAGE_WITH_CONNECTION (BigQuery has it)",
        2,
    ),
    ("-ENABLE_ALTER_ARRAY_OPTIONS (BigQuery has it)", 13),
    ("-FOR_IN (BigQuery has it)", 1),
    ("-IS_DISTINCT (BigQuery has it)", 2),
    ("-PIPES (BigQuery has it)", 35),
    ("-QUALIFY (BigQuery has it)", 3),
    ("-REMOTE_FUNCTION (BigQuery has it)", 4),
    ("-REPEAT (BigQuery has it)", 1),
    ("ALIGN reserved differently", 77),
    ("GRAPH_TABLE reserved differently", 3),
    (
        "PARTITION BY inside a TABLE argument (newer than BigQuery's parser)",
        3,
    ),
    ("QUALIFY reserved differently", 9),
    (
        "an UPDATE without its SET clause (measured BigQuery diagnostic)",
        3,
    ),
    ("macro expansion", 42),
    ("supported_generic_entity_types", 6),
    ("supported_generic_sub_entity_types", 4),
];

#[derive(Debug)]
pub struct Run {
    pub cases: Vec<Case>,
    pub evaluations: Evaluations,
    /// The cases scored against BigQuery instead of their recording.
    pub overrides: BTreeMap<String, Override>,
}

pub fn score() -> Run {
    let (cases, unreadable) = corpus::read(&testdata_dir());
    let verified = expectations::read_verified();
    let upstream_trees = expectations::upstream_trees();
    let mut evaluations = Evaluations::new();
    let mut overrides = BTreeMap::new();
    for case in &cases {
        let mut evaluation = outcome::evaluate(case);
        let key = case.key();
        let matches_recording = evaluation.reason.is_none();
        if let Some(cause) = applicability::needs_override(case)
            && (!matches_recording || cause.is_certain)
        {
            let sibling = expectations::sibling_tree(case, &cases);
            let upstream_tree = upstream_trees.get(&key).map(String::as_str);
            let mut entry = expectations::bigquery_output(
                case,
                cause,
                verified.get(&key),
                sibling,
                upstream_tree,
            );
            entry.matches_recording = matches_recording;
            evaluation.reason = entry.reason.or(Some(Reason::ParserSettings));
            evaluation.expected.clone_from(&entry.output);
            overrides.insert(key.clone(), entry);
        }
        evaluations.insert(key, evaluation);
    }
    for file in unreadable {
        for n in 1..=file.approximate_cases {
            let (file, total) = (&file.file, file.approximate_cases);
            evaluations.insert(
                format!(
                    "{file}{}(unreadable case {n} of {total})",
                    status::KEY_SEPARATOR
                ),
                Evaluation {
                    reason: Some(Reason::NotUtf8),
                    expected: String::new(),
                    actual: String::new(),
                },
            );
        }
    }
    Run {
        cases,
        evaluations,
        overrides,
    }
}

impl Run {
    pub fn rows(&self) -> status::Rows {
        shared::rows(&self.evaluations)
    }

    /// How many cases are scored against BigQuery for each cause.
    pub fn override_census(&self) -> BTreeMap<&str, usize> {
        let mut census = BTreeMap::new();
        for entry in self.overrides.values() {
            *census.entry(entry.why.as_str()).or_default() += 1;
        }
        census
    }
}
