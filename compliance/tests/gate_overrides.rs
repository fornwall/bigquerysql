#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashMap};

use bigquerysql_compliance::analyzer::{
    self, applicability, corpus::Expected, corpus::split_position, outcome::Evaluation,
    outcome::RESOLVED_SUCCESSFULLY,
};
use bigquerysql_compliance::feature::{self, LanguageFeature};

const MEASURED_ACCEPTANCES_BESIDE_AN_UNLISTED_GATE: &[(&str, &str)] = &[];

fn is_a_gate_sentence_of_a_feature_bigquery_has(recorded: &str) -> bool {
    let (message, _) = split_position(recorded);
    let Some(sentence) = message.strip_prefix("ERROR: ") else {
        return false;
    };
    let unprefixed = sentence.strip_prefix("Syntax error: ").unwrap_or(sentence);
    feature::enabled_features().any(|feature| {
        let info = feature.info();
        info.is_analyzer_gate_error(sentence)
            || info
                .gate_errors
                .iter()
                .any(|gate| unprefixed.starts_with(gate))
    })
}

#[test]
fn a_gate_override_never_stands_where_the_feature_on_recording_refuses_for_another_reason() {
    let run = analyzer::score();
    let mut by_input: HashMap<(&str, &str), Vec<&analyzer::corpus::Case>> = HashMap::new();
    for case in &run.cases {
        by_input
            .entry((case.file.as_str(), case.sql.as_str()))
            .or_default()
            .push(case);
    }
    let mut compared = 0;
    let mut unexplained = Vec::new();
    let mut excused = BTreeSet::new();
    for case in &run.cases {
        let evaluation = &run.evaluations[&case.key()];
        if !evaluation.actual.starts_with(RESOLVED_SUCCESSFULLY) {
            continue;
        }
        let accepted = Evaluation {
            reason: evaluation.reason,
            expected: evaluation.expected.clone(),
            actual: RESOLVED_SUCCESSFULLY.to_string(),
        };
        let Some(why) =
            applicability::recorded_gate_error_for_a_feature_bigquery_has(case, &accepted)
        else {
            continue;
        };
        let gated = why
            .strip_prefix("the case left FEATURE_")
            .and_then(|rest| rest.split_once(" off"))
            .and_then(|(name, _)| LanguageFeature::from_upstream_name(name))
            .unwrap_or_else(|| panic!("{}: unreadable gate rule answer {why:?}", case.key()));
        let mut features = case.config.features.clone();
        features.insert(gated);
        for sibling in &by_input[&(case.file.as_str(), case.sql.as_str())] {
            if sibling.mode != case.mode || sibling.config.features != features {
                continue;
            }
            compared += 1;
            let Some(Expected::Error { line, .. }) = &sibling.expected else {
                continue;
            };
            if is_a_gate_sentence_of_a_feature_bigquery_has(line) {
                continue;
            }
            if MEASURED_ACCEPTANCES_BESIDE_AN_UNLISTED_GATE
                .iter()
                .any(|(key, _)| *key == case.key())
            {
                excused.insert(case.key());
            } else {
                unexplained.push(format!(
                    "{} (FEATURE_{}) beside {}: {line:?}",
                    case.key(),
                    gated.upstream_name(),
                    sibling.key(),
                ));
            }
        }
    }
    assert!(
        unexplained.is_empty(),
        "these rows are overridden because their recording is a feature's gate, but the same \
         input recorded with that feature on refuses for a reason no feature BigQuery has \
         explains, so the gate is not the input's only refusal and nothing establishes that \
         BigQuery accepts it:\n{}",
        unexplained.join("\n"),
    );
    let stale: Vec<String> = MEASURED_ACCEPTANCES_BESIDE_AN_UNLISTED_GATE
        .iter()
        .filter(|(key, _)| !excused.contains(*key))
        .map(|(key, evidence)| format!("{key} ({evidence})"))
        .collect();
    assert!(
        stale.is_empty(),
        "these listed acceptances no longer stand beside an unlisted gate, so their entries \
         are stale:\n{}",
        stale.join("\n"),
    );
    assert!(
        compared >= 100,
        "only {compared} gate overrides have a feature-on recording to compare against",
    );
}
