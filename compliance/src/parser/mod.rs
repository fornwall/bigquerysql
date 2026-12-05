use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::harness::status;

pub mod applicability;
pub mod corpus;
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

#[derive(Debug, PartialEq, Eq)]
pub struct Excuse<'a> {
    pub cases: usize,
    pub why: &'a str,
}

#[rustfmt::skip]
pub const OVERRIDE_CENSUS: &[Excuse] = &[
    Excuse { cases: 1, why: "+ALLOW_SLASH_PATHS, +FOR_UPDATE, +OPTIONS_FROM_STRUCT (BigQuery lacks)" },
    Excuse { cases: 1, why: "gate error for FOR_IN (BigQuery has it)" },
    Excuse { cases: 1, why: "gate error for REPEAT (BigQuery has it)" },
    Excuse { cases: 2, why: "+ALLOW_SLASH_PATHS (BigQuery lacks)" },
    Excuse { cases: 2, why: "+STATEMENT_WITH_PIPE_OPERATORS (BigQuery lacks)" },
    Excuse { cases: 2, why: "PARTITION BY inside a TABLE argument (newer than the service's parser)" },
    Excuse { cases: 2, why: "gate error for CREATE_FUNCTION_LANGUAGE_WITH_CONNECTION (BigQuery has it)" },
    Excuse { cases: 2, why: "gate error for IS_DISTINCT (BigQuery has it)" },
    Excuse { cases: 3, why: "GRAPH_TABLE reserved differently" },
    Excuse { cases: 3, why: "an UPDATE without its SET clause (measured BigQuery diagnostic)" },
    Excuse { cases: 3, why: "gate error for ALLOW_CONSECUTIVE_ON (BigQuery has it)" },
    Excuse { cases: 3, why: "gate error for QUALIFY (BigQuery has it)" },
    Excuse { cases: 4, why: "gate error for REMOTE_FUNCTION (BigQuery has it)" },
    Excuse { cases: 4, why: "supported_generic_sub_entity_types" },
    Excuse { cases: 5, why: "+ORDERED_PRIMARY_KEYS (BigQuery lacks)" },
    Excuse { cases: 6, why: "supported_generic_entity_types" },
    Excuse { cases: 9, why: "+RUN_STATEMENT, +STATEMENT_WITH_PIPE_OPERATORS (BigQuery lacks)" },
    Excuse { cases: 9, why: "+TTL (BigQuery lacks)" },
    Excuse { cases: 9, why: "QUALIFY reserved differently" },
    Excuse { cases: 12, why: "the GQL operation block's expected-token set (measured BigQuery diagnostic)" },
    Excuse { cases: 13, why: "expected-token set for ENABLE_ALTER_ARRAY_OPTIONS (BigQuery has it)" },
    Excuse { cases: 20, why: "gate error for ALLOW_DASHES_IN_TABLE_NAME (BigQuery has it)" },
    Excuse { cases: 22, why: "+SPANNER_LEGACY_DDL (BigQuery lacks)" },
    Excuse { cases: 23, why: "the DELETE USING clause (newer than the service's parser)" },
    Excuse { cases: 35, why: "gate error for PIPES (BigQuery has it)" },
    Excuse { cases: 37, why: "+FOR_UPDATE (BigQuery lacks)" },
    Excuse { cases: 42, why: "macro expansion" },
    Excuse { cases: 55, why: "+ALLOW_SLASH_PATHS, +FOR_UPDATE (BigQuery lacks)" },
    Excuse { cases: 77, why: "ALIGN reserved differently" },
];

#[derive(Debug, PartialEq, Eq)]
pub struct OutOfReach<'a> {
    pub key: &'a str,
    pub cases: usize,
    pub why: &'a str,
}

#[rustfmt::skip]
pub const OUT_OF_REACH: &[OutOfReach] = &[
    OutOfReach { key: "create_sql_function.test :: ", cases: 1, why: "no expected output recorded" },
    OutOfReach { key: "literals_structurally_invalid.test", cases: 6, why: "input is not valid UTF-8" },
];

#[derive(Default)]
pub struct Run {
    pub cases: Vec<Case>,
    pub evaluations: HashMap<String, Evaluation>,
    pub rows: status::Rows,
    pub breakdown: BTreeMap<Reason, usize>,
    pub overrides: BTreeMap<String, Override>,
    pub override_buckets: BTreeMap<String, usize>,
    pub self_contradicting: Vec<(String, String)>,
    pub unreachable: BTreeMap<String, (usize, &'static str)>,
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
            if let Some(cause) = applicability::needs_override(case).or_else(|| {
                verified
                    .get(&key)
                    .and_then(|answer| applicability::verified_diagnostic_override(case, answer))
            }) && (!evaluation.passed() || cause.is_precise())
            {
                *run.override_buckets.entry(cause.bucket()).or_insert(0) += 1;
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
                    why: cause.bucket(),
                };
                let reason = entry.reason();
                if entry.tree_unasked() {
                    run.tree_unasked.insert(key.clone(), cause.bucket());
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
                            run.unaskable.insert(key.clone(), cause.bucket());
                        } else if entry.output.starts_with("PARSES:") {
                            run.tree_pass += 1;
                        } else {
                            run.error_pass += 1;
                        }
                    }
                }
                if evaluation.passed() {
                    run.self_contradicting.push((key.clone(), cause.describe()));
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
        for (key, evaluation) in &run.evaluations {
            let Some(reason) = evaluation.reason else {
                continue;
            };
            if reason.reach() == Reach::Never {
                run.unreachable.insert(key.clone(), (1, reason.label()));
            }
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
            run.unreachable.insert(
                file.file.clone(),
                (file.approximate_cases, Reason::NotUtf8.label()),
            );
        }

        run
    }

    pub fn counts(&self) -> status::Counts {
        status::counts(&self.rows)
    }

    pub fn out_of_reach_rows(&self) -> Vec<OutOfReach<'_>> {
        self.unreachable
            .iter()
            .map(|(key, (cases, why))| OutOfReach {
                key,
                cases: *cases,
                why,
            })
            .collect()
    }

    pub fn excuses(&self) -> Vec<Excuse<'_>> {
        let mut out: Vec<Excuse<'_>> = self
            .override_buckets
            .iter()
            .map(|(why, cases)| Excuse { cases: *cases, why })
            .collect();
        out.sort_by_key(|excuse| (excuse.cases, excuse.why));
        out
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
