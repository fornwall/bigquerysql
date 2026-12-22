#![forbid(unsafe_code)]

use bigquerysql_compliance::{corpus, feature};

/// The name in the first `LanguageFeatureEnabled(FEATURE_name)`.
fn tested_feature(cc: &str) -> Option<&str> {
    let (_, name) = cc.split_once("LanguageFeatureEnabled(FEATURE_")?;
    Some(name.split_once(')')?.0)
}

/// GoogleSQL checks that the features another one needs are on too:
///
/// ```cc
/// if (options.language().LanguageFeatureEnabled(FEATURE_A)) {
///   GOOGLESQL_RET_CHECK(options.language().LanguageFeatureEnabled(FEATURE_B));
/// ```
#[test]
fn every_enabled_feature_has_the_features_it_needs() {
    let path = "googlesql/public/analyzer_options.cc";
    let path = corpus::checkout_root().expect("a corpus").join(path);
    let text = std::fs::read_to_string(&path).expect("read analyzer_options.cc");
    let (_, body) = text
        .split_once("absl::Status ValidateAnalyzerOptions(")
        .expect("the function that checks the options");
    let (body, _) = body.split_once("\n}").expect("its end");

    let is_enabled = |name| feature::find(name).is_some_and(|feature| feature.enabled);
    let mut needs = Vec::new();
    for (at, _) in body.match_indices("GOOGLESQL_RET_CHECK(") {
        let check = body[at..].split(';').next().unwrap_or_default();
        let Some(needed) = tested_feature(check) else {
            continue;
        };
        let condition = body[..at].rfind("if (options.language().LanguageFeatureEnabled(FEATURE_");
        let by = condition.and_then(|at| tested_feature(&body[at..]));
        let by = by.unwrap_or_else(|| panic!("every configuration needs {needed}"));
        assert!(
            !is_enabled(by) || is_enabled(needed),
            "{by}, which src/features.txt enables, needs {needed}"
        );
        needs.push((by, needed));
    }
    assert!(
        needs.contains(&("COLLATION_SUPPORT", "ANNOTATION_FRAMEWORK")),
        "{needs:?}"
    );
}
