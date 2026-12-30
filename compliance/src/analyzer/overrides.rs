//! Where a recorded outcome differs from ours because BigQuery's does: the rules in
//! `overrides.txt`, and the errors of the features a case sets differently from BigQuery.

use std::sync::LazyLock;

use crate::analyzer::corpus::{Case, Mode, ProductMode, split_position};
use crate::analyzer::outcome::RESOLVED_SUCCESSFULLY;
use crate::feature::{self, FEATURES, Feature, wildcard};
use crate::harness::outcome::Reason;

struct Rule {
    /// `None` where the recording stands and the case fails.
    reason: Option<Reason>,
    feature: Option<&'static Feature>,
    evidence: String,
    /// Each condition by its kind: `+`, `-`, `~`, `file:`, `sql:` or `despite:`.
    conditions: Vec<(&'static str, &'static str)>,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    include_str!("overrides.txt")
        .split("\n\n")
        .filter(|block| !block.starts_with('#'))
        .map(Rule::parse)
        .collect()
});

impl Rule {
    fn parse(block: &'static str) -> Rule {
        let mut lines = block.lines();
        let scope = lines.next().unwrap_or_default();
        let feature = scope
            .strip_prefix("[feature ")
            .and_then(|name| feature::find(name.strip_suffix(']')?));
        let reason = match (scope, feature) {
            (_, Some(feature)) => Some(Reason::for_feature(feature)),
            ("[failing]", _) => None,
            ("[configuration]", _) => Some(Reason::ConfigurationBigQueryLacks),
            ("[product mode]", _) => Some(Reason::ProductModeInternal),
            ("[ignored configuration]", _) => Some(Reason::InapplicableConfiguration),
            ("[ignored keyword]", _) => Some(Reason::ReservedKeywordBigQueryLacks),
            ("[ignored capability]", _) => Some(Reason::CatalogObjectCapabilityBigQueryLacks),
            _ => panic!("{scope} is not the reason of a rule"),
        };
        let (conditions, evidence): (Vec<_>, Vec<_>) = lines.partition(|line| {
            let kind = line.split(' ').next().unwrap_or_default();
            matches!(kind, "+" | "-" | "~" | "file:" | "sql:" | "despite:")
        });
        Rule {
            reason,
            feature,
            evidence: evidence.join(" "),
            conditions: conditions
                .iter()
                .filter_map(|line| line.split_once(' '))
                .collect(),
        }
    }

    fn conditions(&self, of: &str) -> impl Iterator<Item = &'static str> {
        self.conditions
            .iter()
            .filter(move |(kind, _)| *kind == of)
            .map(|(_, text)| *text)
    }

    /// The evidence, if this rule accounts for `ours` differing from `recorded`.
    fn explains(
        &self,
        case: &Case,
        ours: &str,
        recorded: &str,
        options: &[&str],
    ) -> Option<String> {
        let applies = match self.feature {
            Some(feature) => case.config.features.contains(feature.name) != feature.enabled,
            None => {
                self.reason != Some(Reason::ProductModeInternal)
                    || case.config.product_mode == ProductMode::Internal
            }
        };
        let reached = self.reason.is_none()
            || options.iter().all(|option| {
                self.conditions("despite:")
                    .any(|allowed| allowed == *option)
            });
        let rewordings: Vec<_> = self.conditions("~").collect();
        let reworded = rewordings.iter().fold(ours.to_owned(), |text, rewording| {
            let (from, to) = rewording.split_once(" =>").unwrap_or((rewording, ""));
            let unescape = |text: &str| text.replace("\\n", "\n");
            text.replace(&unescape(from), &unescape(to.trim_start_matches(' ')))
        });
        if !applies
            || !reached
            || !rewordings.is_empty() && (reworded == ours || reworded != recorded)
        {
            return None;
        }

        let mut evidence = self.evidence.clone();
        for (kind, name) in [
            ("file:", "{file}"),
            ("sql:", "{sql}"),
            ("+", "{ours}"),
            ("-", "{recorded}"),
        ] {
            if self.conditions(kind).next().is_some() {
                let matched = self
                    .conditions(kind)
                    .find_map(|pattern| matching(kind, pattern, case, ours, recorded))?;
                evidence = evidence.replace(name, matched);
            }
        }
        Some(evidence)
    }
}

/// The text the first `*` of a condition stands for, if the condition holds.
fn matching<'t>(
    kind: &str,
    pattern: &str,
    case: &'t Case,
    ours: &'t str,
    recorded: &'t str,
) -> Option<&'t str> {
    let message = |text: &'t str| text.trim_prefix("ERROR: ");
    match (kind, pattern) {
        ("+", "resolved") => (ours == RESOLVED_SUCCESSFULLY).then_some(""),
        ("-", "tree") => (!recorded.starts_with("ERROR: ")).then_some(""),
        ("-", "error") => recorded.starts_with("ERROR: ").then_some(""),
        ("-", "later error") => (!is_earlier_error(recorded, ours)).then_some(""),
        ("+", _) => wildcard(pattern, message(ours)),
        ("-", _) => wildcard(pattern, message(recorded)),
        ("file:", _) => wildcard(pattern, &case.file),
        _ => wildcard(pattern, case.sql.trim()),
    }
}

/// Whether `recorded` is an error at an earlier position than `ours`, or at an unknown one.
fn is_earlier_error(recorded: &str, ours: &str) -> bool {
    let line_and_column = |error: &str| {
        let (line, column) = split_position(error).1?.split_once(':')?;
        Some((line.parse::<u32>().ok()?, column.parse::<u32>().ok()?))
    };
    recorded.starts_with("ERROR: ")
        && !matches!(
            (line_and_column(recorded), line_and_column(ours)),
            (Some(recorded), Some(ours)) if recorded >= ours
        )
}

/// The feature whose setting in the case, where BigQuery's differs, explains the difference:
/// ours is an error of BigQuery's setting, or the recording one of the case's setting where we
/// went on. A standalone type has no other error to go on to.
pub fn feature_explaining(case: &Case, ours: &str, recorded: &str) -> Option<&'static Feature> {
    let goes_on = case.config.mode == Mode::Type
        || ours == RESOLVED_SUCCESSFULLY
        || wildcard("ERROR: * does not support the * date part*", ours).is_some()
        || wildcard("ERROR: * does not support AT TIME ZONE*", ours).is_some();
    FEATURES
        .iter()
        .filter(|feature| case.config.features.contains(feature.name) != feature.enabled)
        .filter(|feature| {
            feature.is_error_with(feature.enabled, ours)
                || goes_on && feature.is_error_with(!feature.enabled, recorded)
        })
        // GoogleSQL looks up a type before the feature for its other name.
        .min_by_key(|feature| feature.name == "DECIMAL_ALIAS")
}

/// Why BigQuery answers `ours` and not `recorded`, and `ours` with the evidence. `options` are the
/// case's driver options that could explain the difference and that this crate cannot reproduce.
pub fn find(case: &Case, ours: &str, recorded: &str, options: &[&str]) -> Option<(Reason, String)> {
    let rule = RULES
        .iter()
        .find_map(|rule| Some((rule.reason, rule.explains(case, ours, recorded, options)?)));
    if let Some((reason, evidence)) = rule {
        return Some(match reason? {
            reason @ (Reason::ReservedKeywordBigQueryLacks
            | Reason::CatalogObjectCapabilityBigQueryLacks) => (reason, evidence),
            reason => (reason, format!("{ours}\n\n({evidence})")),
        });
    }
    // Both take effect only past a feature's gate: pruning once the statement is resolved, the
    // evaluator on an operand (resolver_query.cc:21241, resolver_expr.cc:1461).
    let feature = feature_explaining(case, ours, recorded).filter(|_| {
        options
            .iter()
            .all(|option| ["prune_unused_columns", "use_constant_evaluator"].contains(option))
    })?;
    let name = feature.name;
    Some(if case.config.mode == Mode::Type && feature.enabled {
        (
            Reason::InapplicableConfiguration,
            format!(
                "standalone type recording rejects FEATURE_{name}, disabled in this case but \
                 always available in BigQuery; the recorded gate is at the parsed type or \
                 parameter list. CREATE TABLE dry runs against bigquerytest-503519 on 2026-11-03 \
                 accepted NUMERIC, BIGNUMERIC, DECIMAL, BIGDECIMAL, TIME, DATETIME, GEOGRAPHY, \
                 JSON and STRING(10); STRING(0) instead reached its positive-length check"
            ),
        )
    } else {
        (
            Reason::for_feature(feature),
            format!("{ours}\n\n(the case sets FEATURE_{name} differently from BigQuery)"),
        )
    })
}

#[test]
fn every_rule_pattern_and_error_accounts_for_a_corpus_case() {
    use crate::analyzer::{corpus, outcome, testdata_dir};
    use std::collections::BTreeSet;

    let catalog = crate::reference::catalog::sample_catalog();
    let mut unused: BTreeSet<_> = RULES
        .iter()
        .flat_map(|rule| {
            rule.conditions
                .iter()
                .map(|condition| (rule.evidence.as_str(), *condition))
        })
        .filter(|(_, (kind, _))| !matches!(*kind, "~" | "despite:"))
        .chain(FEATURES.iter().flat_map(|feature| {
            let [off, on] = &feature.errors;
            let off = off.iter().map(|error| (feature.name, ("off", *error)));
            off.chain(on.iter().map(|error| (feature.name, ("on", *error))))
        }))
        .collect();
    for case in corpus::read(&testdata_dir()) {
        let evaluation = outcome::evaluate_against_recording(&case, &catalog);
        if !evaluation.reason.is_some_and(Reason::is_comparison) {
            continue;
        }
        let (ours, recorded) = (&evaluation.actual, &evaluation.expected);
        let options = outcome::options_explaining(&case, &evaluation);
        let rule = RULES
            .iter()
            .find(|rule| rule.explains(&case, ours, recorded, &options).is_some());
        if let Some(rule) = rule {
            unused.retain(|(evidence, (kind, pattern))| {
                *evidence != rule.evidence
                    || matching(kind, pattern, &case, ours, recorded).is_none()
            });
        } else if let Some(feature) = feature_explaining(&case, ours, recorded) {
            let message = |text| split_position(text).0.trim_prefix("ERROR: ");
            unused.retain(|(name, (_, error))| {
                *name != feature.name
                    || [ours, recorded]
                        .iter()
                        .all(|text| wildcard(error, message(text)).is_none())
            });
        }
    }
    assert!(unused.is_empty(), "{unused:#?}");
}
