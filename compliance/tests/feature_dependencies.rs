#![forbid(unsafe_code)]

use bigquerysql_compliance::corpus;
use bigquerysql_compliance::feature::LanguageFeature;

const ANALYZER_OPTIONS_CC: &str = "googlesql/public/analyzer_options.cc";
const VALIDATOR_HEAD: &str = "absl::Status ValidateAnalyzerOptions(";
const IF_HEAD: &str = "if (options.language().LanguageFeatureEnabled(FEATURE_";
const RET_CHECK_HEAD: &str = "GOOGLESQL_RET_CHECK(";
const ENABLED_TEST: &str = "LanguageFeatureEnabled(FEATURE_";

fn analyzer_options_cc() -> String {
    let root = corpus::checkout_root().unwrap_or_else(|| panic!("{}", corpus::missing()));
    let path = root.join(ANALYZER_OPTIONS_CC);
    std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e}. {}",
            path.display(),
            corpus::incomplete()
        )
    })
}

fn validator_body(text: &str) -> &str {
    let at = text.find(VALIDATOR_HEAD).unwrap_or_else(|| {
        panic!("{ANALYZER_OPTIONS_CC} defines no `{VALIDATOR_HEAD}`, so this scan reads nothing")
    });
    let rest = &text[at..];
    let end = rest
        .find("\n}")
        .expect("ValidateAnalyzerOptions closes at column zero");
    &rest[..end]
}

fn feature_name_after(text: &str, at: usize) -> Option<String> {
    let rest = text.get(at..)?;
    let end = rest.find(')')?;
    let name = rest[..end].trim();
    let spelled = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
    (!name.is_empty() && name.chars().all(spelled)).then(|| format!("FEATURE_{name}"))
}

fn requirements(body: &str) -> Vec<(Option<String>, String)> {
    let mut pairs = Vec::new();
    for (at, _) in body.match_indices(RET_CHECK_HEAD) {
        let statement = &body[at..at + body[at..].find(';').unwrap_or(body.len() - at)];
        let Some(required) = statement
            .find(ENABLED_TEST)
            .and_then(|inside| feature_name_after(statement, inside + ENABLED_TEST.len()))
        else {
            continue;
        };
        let guard = body[..at]
            .rfind(IF_HEAD)
            .and_then(|head| feature_name_after(body, head + IF_HEAD.len()));
        pairs.push((guard, required));
    }
    pairs
}

#[test]
fn the_scan_pairs_a_ret_check_with_the_feature_test_that_guards_it() {
    let guarded = "  if (options.language().LanguageFeatureEnabled(FEATURE_A)) {\n    \
                   GOOGLESQL_RET_CHECK(\n        \
                   options.language().LanguageFeatureEnabled(FEATURE_B))\n        \
                   << \"words\";\n  }\n";
    assert_eq!(
        requirements(guarded),
        vec![(Some("FEATURE_A".to_string()), "FEATURE_B".to_string())],
    );

    let unguarded = "  GOOGLESQL_RET_CHECK(\n      \
                     options.language().LanguageFeatureEnabled(FEATURE_B));\n";
    assert_eq!(
        requirements(unguarded),
        vec![(None, "FEATURE_B".to_string())],
        "a feature RET_CHECK under no feature test is a demand on every configuration, and the \
         scan must hand that back as a missing guard rather than borrow one from further up the \
         function",
    );

    let unrelated = "  GOOGLESQL_RET_CHECK(options.positional_query_parameters().empty())\n      \
                     << \"words\";\n";
    assert!(
        requirements(unrelated).is_empty(),
        "a RET_CHECK naming no feature is not a feature dependency",
    );
}

#[test]
fn no_feature_this_crate_enables_needs_one_it_leaves_off() {
    let pairs = requirements(validator_body(&analyzer_options_cc()));
    assert!(
        pairs.contains(&(
            Some("FEATURE_COLLATION_SUPPORT".to_string()),
            "FEATURE_ANNOTATION_FRAMEWORK".to_string(),
        )),
        "the scan of {ANALYZER_OPTIONS_CC}'s ValidateAnalyzerOptions read {pairs:?}, and \
         COLLATION_SUPPORT requiring ANNOTATION_FRAMEWORK is not among them. The scan is \
         deliberately crude — it walks `{RET_CHECK_HEAD}` occurrences and pairs each with the \
         nearest enclosing `{IF_HEAD}…)` — so a rewrite upstream surfaces here rather than as an \
         empty list that enforces nothing. Read the function before editing this line: if \
         upstream dropped the requirement, the `note`s in src/feature.rs that cite \
         analyzer_options.cc need the same news",
    );

    for (guard, required) in &pairs {
        let requiring = guard.as_ref().unwrap_or_else(|| {
            panic!(
                "ValidateAnalyzerOptions requires {required} under no `{IF_HEAD}…)` guard, so \
                 upstream now demands it of every configuration rather than of one enabling another \
                 feature."
            )
        });
        let Some(feature) = LanguageFeature::from_upstream_name(requiring) else {
            continue;
        };
        if !feature.enabled() {
            continue;
        }
        let held =
            LanguageFeature::from_upstream_name(required).is_some_and(LanguageFeature::enabled);
        assert!(
            held,
            "src/feature.rs enables {requiring} and does not enable {required}, a pair \
             upstream refuses to build AnalyzerOptions from at all. Nothing in this workspace \
             constructs an upstream AnalyzerOptions, so no other test fails on its own — but \
             `upstream_feature_spec()` is this crate's statement of BigQuery's LanguageOptions, \
             and a statement real GoogleSQL rejects outright describes no service. It is what \
             the `googlesql-frontend` reference is configured with, so a rejected pair would \
             cost every differential answer at once. Enabling {required} is a verdict like any \
             other and owes its row the evidence",
        );
    }
}
