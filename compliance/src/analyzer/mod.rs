use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::harness::status;

pub mod applicability;
mod civiltime;
pub mod corpus;
pub mod ddl_pseudo_columns;
pub mod expectations;
mod kll_configuration;
mod option_names;
mod options_context;
pub mod outcome;
pub mod report;
mod tables_looked_up_first;
mod type_configuration;
mod value_table_targets;

use corpus::{Case, Expected};
use outcome::{Evaluation, Reach, Reason};

pub const TIER: status::Tier = status::Tier {
    name: "analyzer",
    data_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/data/analyzer"),
    update_command: crate::UPDATE_COMMAND,
};

pub const TESTDATA: &str = "googlesql/analyzer/testdata";

const SYNTAX_LEDGER_BUCKET: &str =
    "the live service's own syntax error (data/analyzer/bigquery_syntax_verified.txt)";

pub fn testdata_dir() -> PathBuf {
    crate::corpus::testdata_dir(TESTDATA).unwrap_or_else(|why| panic!("{why}"))
}

pub fn score() -> Run {
    Run::scan(&testdata_dir())
}

#[derive(Debug, Default)]
pub struct Run {
    pub cases: Vec<Case>,
    pub files: usize,
    pub evaluations: HashMap<String, Evaluation>,
    pub rows: status::Rows,
    pub breakdown: BTreeMap<Reason, usize>,
    pub override_buckets: BTreeMap<&'static str, usize>,
    pub tree_pass: usize,
    pub error_pass: usize,
    pub catalog_gaps: BTreeMap<String, usize>,
    pub unlisted_catalog_names: BTreeMap<String, usize>,
    pub not_table_names: BTreeMap<String, usize>,
    pub unmodelled_features: BTreeMap<String, usize>,
    pub unsupported_by_file: BTreeMap<String, usize>,
    pub syntax_verified: BTreeMap<String, crate::harness::ledger::Verified>,
    pub syntax_verdicts: expectations::SyntaxVerdicts,
}

fn configuration_bigquery_lacks(evaluation: &Evaluation) -> Option<String> {
    const CHECKS: &[fn(&Evaluation) -> Option<String>] = &[
        applicability::statement_kind_bigquery_does_not_analyze,
        applicability::connection_name_bigquery_cannot_place,
        applicability::aggregate_shape_bigquery_refuses,
        applicability::multilevel_rewrite_bigquery_refuses,
        applicability::report_format_bigquery_refuses,
        applicability::differential_privacy_function_bigquery_lacks,
        applicability::generic_object_type_bigquery_lacks,
        applicability::keyset_type_list_bigquery_lacks,
        applicability::unpivot_correlation_wording_bigquery_keeps,
        applicability::materialized_view_base_table_bigquery_adds,
        applicability::ddl_pseudo_columns_in_a_ctas_bigquery_lacks,
        applicability::measured_refusal,
    ];
    CHECKS.iter().find_map(|check| check(evaluation))
}

/// Why the recording of a case that fails its comparison does not apply to
/// BigQuery at all, which makes its row `ignored`.
fn recording_does_not_apply(case: &Case) -> Option<(Reason, String)> {
    applicability::reserved_keyword_bigquery_lacks(case)
        .map(|why| (Reason::ReservedKeywordBigQueryLacks, why))
        .or_else(|| {
            type_configuration::recorded_type_gate_bigquery_does_not_expose(case)
                .map(|why| (Reason::InapplicableConfiguration, why))
        })
}

/// The checks that read the case's own SQL or configuration, in the order they
/// are asked. Each entry is one decision; the order between them is the file's,
/// and a check reached later only sees what the earlier ones declined.
type Reclassification = fn(&Case, &Evaluation) -> Option<String>;

const RECLASSIFICATIONS: &[(Reclassification, Reason)] = &[
    (
        kll_configuration::unavailable_builtin,
        Reason::InapplicableConfiguration,
    ),
    (
        applicability::vector_configuration_bigquery_lacks,
        Reason::InapplicableConfiguration,
    ),
    (
        applicability::product_mode_bigquery_lacks,
        Reason::ProductModeInternal,
    ),
    (
        applicability::gate_error_for_a_feature_bigquery_lacks,
        Reason::FeatureOnBigQueryLacksIt,
    ),
    (
        applicability::missing_name_of_a_feature_bigquery_lacks,
        Reason::FeatureOnBigQueryLacksIt,
    ),
    (
        applicability::missing_name_of_a_feature_bigquery_has,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        applicability::recorded_error_of_a_feature_bigquery_lacks,
        Reason::FeatureOnBigQueryLacksIt,
    ),
    (
        applicability::lateral_reference_bigquery_lacks,
        Reason::FeatureOnBigQueryLacksIt,
    ),
    (
        applicability::grantee_list_shape_under_a_feature_bigquery_has,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        applicability::recorded_gate_error_for_a_feature_bigquery_has,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        civiltime::recorded_missing_builtin_with_disabled_feature,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        civiltime::recorded_date_part_error_without_extended_signature,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        civiltime::recorded_missing_builtin_answered_with_its_date_part_refusal,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        civiltime::recorded_gate_error_answered_with_a_date_part_refusal,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        applicability::recorded_body_clause_under_a_feature_bigquery_has,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        applicability::recorded_concat_listing_without_graph_paths,
        Reason::FeatureOffBigQueryHasIt,
    ),
    (
        applicability::recorded_module_context_refusal,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::procedure_option_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::braced_constructor_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::map_expression_type_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::plain_create_index_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::quantified_comparison_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::like_subquery_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::like_fixture_subquery_bigquery_refuses,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        applicability::measure_output_hint_bigquery_omits,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        option_names::unknown_option_bigquery_raises_first,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        option_names::missing_export_uri_bigquery_raises_first,
        Reason::ConfigurationBigQueryLacks,
    ),
    (
        option_names::missing_training_options_bigquery_raises_first,
        Reason::ConfigurationBigQueryLacks,
    ),
];

pub fn comparison_reclassification(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<(Reason, String)> {
    RECLASSIFICATIONS
        .iter()
        .find_map(|(check, reason)| check(case, evaluation).map(|why| (*reason, why)))
        .or_else(|| {
            configuration_bigquery_lacks(evaluation)
                .map(|why| (Reason::ConfigurationBigQueryLacks, why))
        })
}

impl Run {
    pub fn scan(dir: &Path) -> Run {
        let cases = corpus::read(dir);
        let files = cases
            .iter()
            .map(|c| c.file.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        let catalog = crate::reference::catalog::sample_catalog();

        let syntax_verified = expectations::read_syntax_verified();
        let syntax_verdicts = expectations::build_syntax_verdicts(&cases, &syntax_verified);
        let mut run = Run {
            cases,
            files,
            syntax_verified,
            syntax_verdicts,
            ..Run::default()
        };

        for case in &run.cases {
            let key = case.key();
            let overridden = run.syntax_verdicts.in_force.get(&key).map(String::as_str);
            let mut evaluation = outcome::evaluate(case, &catalog, overridden);
            let mut substituted = overridden.map(|_| SYNTAX_LEDGER_BUCKET);

            if let Some(reason) = evaluation.reason
                && applicability::is_a_comparison(reason)
            {
                if let Some((reason, why)) = comparison_reclassification(case, &evaluation) {
                    evaluation.reason = Some(reason);
                    evaluation.actual = format!("{}\n\n({why})", evaluation.actual);
                    substituted = Some(reason.label());
                } else if let Some((reason, why)) = recording_does_not_apply(case) {
                    evaluation.reason = Some(reason);
                    evaluation.actual = why;
                }
            }

            let row = if let Some(reason) = evaluation
                .reason
                .filter(|reason| !applicability::is_an_override(*reason))
            {
                *run.breakdown.entry(reason).or_insert(0) += 1;
                if outcome::IS_A_CATALOG_GAP.contains(&reason) {
                    *run.catalog_gaps
                        .entry(evaluation.actual.clone())
                        .or_insert(0) += 1;
                } else if let Some(missing) = outcome::missing_catalog_object(&evaluation.actual)
                    && !missing.is_the_fixtures()
                    && missing.reason != Reason::CatalogGap
                    && reason.reach() == Reach::Library
                {
                    *run.unlisted_catalog_names
                        .entry(missing.worklist_key())
                        .or_insert(0) += 1;
                }
                if reason == Reason::NotATableName {
                    let name = outcome::missing_catalog_table(&evaluation.actual)
                        .expect("Reason::NotATableName is decided by the message")
                        .to_string();
                    *run.not_table_names.entry(name).or_insert(0) += 1;
                }
                if reason == Reason::Unsupported {
                    *run.unsupported_by_file
                        .entry(case.file.clone())
                        .or_insert(0) += 1;
                }
                for feature in &case.config.unmodelled_features {
                    *run.unmodelled_features.entry(feature.clone()).or_insert(0) += 1;
                }
                row_for(reason, &evaluation.expected, &evaluation.actual)
            } else {
                if evaluation.reason.is_none() && substituted.is_none() {
                    match case.expected {
                        Some(Expected::Tree(_)) => run.tree_pass += 1,
                        _ => run.error_pass += 1,
                    }
                }
                if let Some(bucket) = substituted {
                    *run.override_buckets.entry(bucket).or_insert(0) += 1;
                    status::Row::passing_override()
                } else {
                    status::Row::passing()
                }
            };
            run.rows.insert(key.clone(), row);
            run.evaluations.insert(key, evaluation);
        }

        let counts = run.counts();
        let overrides: usize = run.override_buckets.values().sum();
        assert_eq!(
            run.rows.len(),
            run.total(),
            "every case has exactly one row"
        );
        assert_eq!(
            counts.passing + run.breakdown.values().sum::<usize>(),
            run.total(),
            "every case is passing or counted under exactly one reason",
        );
        assert_eq!(
            counts.overrides, overrides,
            "every `passing(override)` row is counted under one override reason",
        );
        assert_eq!(
            run.tree_pass + run.error_pass + overrides,
            counts.passing,
            "a pass matches a recorded tree, a recorded error, or an override",
        );
        run
    }

    pub fn counts(&self) -> status::Counts {
        status::counts(&self.rows)
    }

    pub fn total(&self) -> usize {
        self.cases.len()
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
    match (reason.reach(), actual.is_empty()) {
        (Reach::Never, true) => status::Row::ignored(reason.label()),
        (Reach::Never, false) => status::Row::ignored(format!("{}: {actual}", reason.label())),
        _ => crate::harness::outcome::failing_row(reason.label(), expected, actual),
    }
}
