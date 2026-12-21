#![forbid(unsafe_code)]

use std::collections::HashMap;

use bigquerysql_compliance::analyzer::{
    self,
    corpus::{Case, Expected, split_position},
    outcome::RESOLVED_SUCCESSFULLY,
    overrides::feature_explaining,
};
use bigquerysql_compliance::feature;

fn is_error_without_a_feature_bigquery_has(error: &str) -> bool {
    let (message, _) = split_position(error);
    let sentence = message.trim_start_matches("ERROR: ");
    let sentence = sentence.strip_prefix("Syntax error: ").unwrap_or(sentence);
    feature::enabled_features().any(|feature| {
        let info = feature.info();
        info.is_error_with(false, error)
            || info
                .gate_errors
                .iter()
                .any(|gate| sentence.starts_with(gate))
    })
}

#[test]
fn a_feature_off_override_never_stands_where_the_feature_on_recording_is_another_error() {
    let run = analyzer::score();
    let mut by_input: HashMap<(&str, &str), Vec<&Case>> = HashMap::new();
    for case in &run.cases {
        by_input
            .entry((case.file.as_str(), case.sql.as_str()))
            .or_default()
            .push(case);
    }
    let mut compared = 0;
    let mut unexplained = Vec::new();
    for case in &run.cases {
        let evaluation = &run.evaluations[&case.key()];
        if !evaluation.actual.starts_with(RESOLVED_SUCCESSFULLY) {
            continue;
        }
        let Some(off) = feature_explaining(case, RESOLVED_SUCCESSFULLY, &evaluation.expected)
            .filter(|feature| feature.enabled())
        else {
            continue;
        };
        let mut features = case.config.features.clone();
        features.insert(off);
        for sibling in &by_input[&(case.file.as_str(), case.sql.as_str())] {
            if sibling.mode != case.mode || sibling.config.features != features {
                continue;
            }
            compared += 1;
            let Some(Expected::Error { line, .. }) = &sibling.expected else {
                continue;
            };
            if is_error_without_a_feature_bigquery_has(line) {
                continue;
            }
            unexplained.push(format!(
                "{} (FEATURE_{}) beside {}: {line:?}",
                case.key(),
                off.upstream_name(),
                sibling.key(),
            ));
        }
    }
    assert!(
        unexplained.is_empty(),
        "these rows are overridden because their recording is the error of a feature that is off, \
         but the same input recorded with that feature on is an error no feature BigQuery has \
         explains, so nothing establishes that BigQuery accepts it:\n{}",
        unexplained.join("\n"),
    );
    assert!(
        compared >= 100,
        "only {compared} feature-off overrides have a feature-on recording to compare against",
    );
}
