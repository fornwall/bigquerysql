//! GoogleSQL's language features and whether BigQuery has them, as `features.txt` lists them.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use crate::corpus::format::split_position;

#[derive(Debug, PartialEq, Eq)]
pub struct Feature {
    /// The name in options.proto, without its `FEATURE_`.
    pub name: &'static str,
    /// Whether BigQuery has the feature.
    pub enabled: bool,
    pub in_maximum: bool,
    pub evidence: &'static str,
    /// How the syntax errors start that GoogleSQL reports only without the feature.
    pub syntax_errors: Vec<&'static str>,
    /// Other errors GoogleSQL reports only without the feature, or only with it.
    errors: [Vec<&'static str>; 2],
}

pub static FEATURES: LazyLock<Vec<Feature>> = LazyLock::new(|| {
    include_str!("features.txt")
        .split("\n\n")
        .filter(|paragraph| !paragraph.starts_with('#'))
        .map(Feature::parse)
        .collect()
});

impl Feature {
    fn parse(paragraph: &'static str) -> Feature {
        let mut lines = paragraph.lines();
        let mut settings = lines.next().unwrap_or_default().split(' ');
        let mut feature = Feature {
            name: settings.next().unwrap_or_default(),
            enabled: settings.next() == Some("on"),
            in_maximum: settings.next() == Some("maximum"),
            evidence: lines.next().unwrap_or_default(),
            syntax_errors: Vec::new(),
            errors: [Vec::new(), Vec::new()],
        };
        for line in lines {
            match line.split_once(": ") {
                Some(("syntax", error)) => feature.syntax_errors.push(error),
                Some(("off", error)) => feature.errors[0].push(error),
                Some(("on", error)) => feature.errors[1].push(error),
                _ => panic!("{line:?} of {} is no error", feature.name),
            }
        }
        feature
    }

    /// Whether `error` is one that GoogleSQL reports only with this feature `on`, or off.
    pub fn is_error_with(&self, on: bool, error: &str) -> bool {
        let Some(message) = split_position(error).0.strip_prefix("ERROR: ") else {
            return false;
        };
        let syntax_error = message.strip_prefix("Syntax error: ").unwrap_or(message);
        let mut errors = self.errors[usize::from(on)].iter();
        errors.any(|error| wildcard(error, message).is_some())
            || !on
                && self
                    .syntax_errors
                    .iter()
                    .any(|error| syntax_error.starts_with(error))
    }
}

/// The features a `language_features` directive sets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureSet {
    pub names: BTreeSet<&'static str>,
    /// Features that are set and not in `features.txt`.
    pub unlisted: BTreeSet<String>,
}

impl FeatureSet {
    pub fn parse(spec: &str) -> FeatureSet {
        let mut set = FeatureSet::default();
        for part in spec.split(',').map(str::trim) {
            let in_preset = |feature: &&Feature| part == "ALL" || feature.in_maximum;
            if part == "MAXIMUM" || part == "ALL" {
                let preset = FEATURES.iter().filter(in_preset);
                set.names.extend(preset.map(|feature| feature.name));
            } else if let Some(name) = part.strip_prefix('+') {
                match find(name) {
                    Some(feature) => _ = set.names.insert(feature.name),
                    None => _ = set.unlisted.insert(name.to_owned()),
                }
            } else if let Some(feature) = part.strip_prefix('-').and_then(find) {
                set.names.remove(feature.name);
            }
        }
        set
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }
}

/// The feature with this name, which may start with `FEATURE_`.
pub fn find(name: &str) -> Option<&'static Feature> {
    let name = name.strip_prefix("FEATURE_").unwrap_or(name);
    FEATURES.iter().find(|feature| feature.name == name)
}

/// BigQuery's features as the language_features of a GoogleSQL test case.
pub fn upstream_feature_spec() -> String {
    let enabled = FEATURES.iter().filter(|feature| feature.enabled);
    enabled.fold(String::from("NONE"), |spec, feature| {
        spec + ",+" + feature.name
    })
}

/// What the first `*` of `pattern` stands for in `text`, if `pattern` matches all of `text`:
/// `*` matches any text, and case is ignored.
pub fn wildcard<'a>(pattern: &str, text: &'a str) -> Option<&'a str> {
    let Some((head, rest)) = pattern.split_once('*') else {
        return text.eq_ignore_ascii_case(pattern).then_some("");
    };
    text.get(..head.len())?
        .eq_ignore_ascii_case(head)
        .then_some(())?;
    let text = &text[head.len()..];
    let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    ends.filter(|end| wildcard(rest, &text[*end..]).is_some())
        .map(|end| &text[..end])
        .next()
}

#[test]
fn a_feature_set_is_a_preset_with_named_changes() {
    let set = FeatureSet::parse("MAXIMUM,ignored,é,-FEATURE_PIPES, +FOR_UPDATE,+NO_SUCH");
    assert!(set.contains("NUMERIC_TYPE") && set.contains("FOR_UPDATE"));
    assert!(!set.contains("PIPES") && !set.contains("ignored"));
    assert!(set.unlisted.iter().eq(["NO_SUCH"]));
    assert_eq!(FeatureSet::parse("NONE"), FeatureSet::default());
}

#[test]
fn a_wildcard_pattern_matches_the_whole_text_and_yields_its_first_star() {
    for (pattern, text, matched) in [
        ("Type not found: x", "type NOT found: X", Some("")),
        ("Type not found: x", "Type not found: xy", None),
        ("found: *; Did*", "found: a; Did you", Some("a")),
        ("*TIME*", "DATETIME_ADD", Some("DATE")),
        ("a*a", "a", None),
    ] {
        assert_eq!(wildcard(pattern, text), matched, "{pattern} on {text}");
    }
}

#[test]
fn the_evidence_for_every_feature_is_a_dry_run_or_an_upstream_line() {
    for feature in FEATURES.iter() {
        let cited = ["`", "dry run", ".cc:", ".proto:"];
        assert!(
            cited.iter().any(|cited| feature.evidence.contains(cited)),
            "{feature:?}"
        );
    }
}
