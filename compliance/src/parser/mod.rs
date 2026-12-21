use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::harness::status;

pub mod applicability;
pub mod corpus;
pub mod evidence;
pub mod expectations;
pub mod outcome;
pub mod report;

use corpus::{Case, Expected};
use expectations::Override;
use outcome::{Evaluation, Reach, Reason};

pub const TIER: status::Tier = status::Tier {
    name: "parser",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/parser"),
    update_command: crate::UPDATE_COMMAND,
};

pub const TESTDATA: &str = "googlesql/parser/testdata";

pub fn testdata_dir() -> PathBuf {
    crate::corpus::testdata_dir(TESTDATA).unwrap_or_else(|why| panic!("{why}"))
}

pub fn score() -> Run {
    Run::scan(&testdata_dir())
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

#[derive(Debug, Default)]
pub struct Run {
    pub cases: Vec<Case>,
    pub evaluations: BTreeMap<String, Evaluation>,
    pub rows: status::Rows,
    pub breakdown: BTreeMap<Reason, usize>,
    pub overrides: BTreeMap<String, Override>,
    pub override_buckets: BTreeMap<String, usize>,
    pub self_contradicting: Vec<(String, String)>,
    pub unreadable_cases: usize,
    pub tree_pass: usize,
    pub error_pass: usize,
    pub tree_unasked: BTreeMap<String, String>,
    pub unaskable: BTreeMap<String, String>,
    pub tree_ledger_read: BTreeSet<String>,
}

impl Run {
    pub fn scan(dir: &Path) -> Run {
        let (cases, unreadable) = corpus::read(dir);
        let verified = expectations::read_verified();
        let upstream_trees = expectations::upstream_trees();
        let unreadable_cases: usize = unreadable.iter().map(|f| f.approximate_cases).sum();
        let mut run = Run {
            cases,
            unreadable_cases,
            ..Run::default()
        };
        let siblings = expectations::SiblingRecordings::index(&run.cases);

        for case in &run.cases {
            let evaluation = outcome::evaluate(case);
            let key = case.key();
            if let Some(cause) = applicability::needs_override(case)
                && (!evaluation.passed() || cause.is_certain)
            {
                *run.override_buckets.entry(cause.text.clone()).or_insert(0) += 1;
                let may_ask = cause.googlesql_frontend_can_be_asked();
                let recorded = match upstream_trees.get(&key) {
                    _ if !may_ask => expectations::RecordedTree::Unavailable,
                    Some(tree) => expectations::RecordedTree::Recorded(tree),
                    None => expectations::RecordedTree::Unasked,
                };
                let verified = verified
                    .get(&key)
                    .filter(|_| expectations::askable_by_dry_run(case));
                let judgement = expectations::bigquery_output(
                    case,
                    verified,
                    siblings.tree_for(case),
                    recorded,
                );
                if judgement.tree_ledger_read {
                    run.tree_ledger_read.insert(key.clone());
                }
                let entry = Override {
                    output: judgement.output,
                    why: cause.text.clone(),
                };
                let reason = entry.reason();
                if entry.tree_unasked() {
                    run.tree_unasked.insert(key.clone(), cause.text.clone());
                }
                match reason {
                    Some(reason) => {
                        *run.breakdown.entry(reason).or_insert(0) += 1;
                        run.rows.insert(
                            key.clone(),
                            row_for(reason, &entry.output, &evaluation.actual),
                        );
                    }
                    None => {
                        run.rows
                            .insert(key.clone(), status::Row::passing_override());
                        if entry.unaskable() {
                            run.unaskable.insert(key.clone(), cause.text.clone());
                        } else if entry.output.starts_with("PARSES:") {
                            run.tree_pass += 1;
                        } else {
                            run.error_pass += 1;
                        }
                    }
                }
                if evaluation.passed() {
                    run.self_contradicting.push((key.clone(), cause.text));
                }
                run.evaluations.insert(
                    key.clone(),
                    Evaluation {
                        reason,
                        expected: entry.output.clone(),
                        actual: evaluation.actual,
                    },
                );
                run.overrides.insert(key, entry);
                continue;
            }
            if evaluation.passed() {
                match case.expected {
                    Some(Expected::Tree(_)) => run.tree_pass += 1,
                    _ => run.error_pass += 1,
                }
                run.rows.insert(key.clone(), status::Row::passing());
            } else {
                let reason = evaluation.reason.expect("not passing");
                *run.breakdown.entry(reason).or_insert(0) += 1;
                run.rows.insert(
                    key.clone(),
                    row_for(reason, &evaluation.expected, &evaluation.actual),
                );
            }
            run.evaluations.insert(key, evaluation);
        }
        if unreadable_cases > 0 {
            *run.breakdown.entry(Reason::NotUtf8).or_insert(0) += unreadable_cases;
        }
        for file in &unreadable {
            run.rows.extend((1..=file.approximate_cases).map(|n| {
                (
                    format!(
                        "{}{}(unreadable case {n} of {})",
                        file.file,
                        status::KEY_SEPARATOR,
                        file.approximate_cases,
                    ),
                    status::Row::ignored(Reason::NotUtf8.label()),
                )
            }));
        }

        assert_eq!(
            run.rows.len(),
            run.total(),
            "every case, the unreadable files' included, has exactly one row",
        );
        assert_eq!(
            run.counts().passing + run.breakdown.values().sum::<usize>(),
            run.total(),
            "every case is passing or counted under exactly one reason",
        );
        run
    }

    pub fn counts(&self) -> status::Counts {
        status::counts(&self.rows)
    }

    pub fn total(&self) -> usize {
        self.cases.len() + self.unreadable_cases
    }

    pub fn cases_with_reason<'a>(&'a self, filter: &'a str) -> impl Iterator<Item = &'a Case> + 'a {
        self.cases.iter().filter(move |case| {
            self.evaluations
                .get(&case.key())
                .and_then(|e| e.reason)
                .is_some_and(|r| r.label().contains(filter))
        })
    }
}

fn row_for(reason: Reason, expected: &str, actual: &str) -> status::Row {
    match reason.reach() {
        Reach::Never => status::Row::ignored(reason.label()),
        _ => crate::harness::outcome::failing_row(reason.label(), expected, actual),
    }
}
