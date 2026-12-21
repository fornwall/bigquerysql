//! Why a parser recording does not apply to BigQuery.

use bigquerysql::dialect;

use crate::feature::{FEATURES, wildcard};
use crate::harness::word::uses_word;
use crate::parser::corpus::{Case, Expected};

/// Why a case is scored against BigQuery's output instead of its recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    pub text: String,
    /// Whether the recording is known to be wrong for BigQuery. Otherwise it stands if we match it.
    pub is_certain: bool,
}

/// The settings a corpus file chooses that BigQuery has no counterpart for.
const MACRO_EXPANSION: &str = "macro expansion";

/// Recordings BigQuery's parser contradicts under the case's own settings: the file, the
/// recorded output and why.
const CONTRADICTED: &[(&str, &str, &str)] = &[
    (
        "dml_update.test",
        "ERROR: Syntax error: Expected keyword SET but got *",
        "an UPDATE without its SET clause (measured BigQuery diagnostic)",
    ),
    (
        "*",
        "*TableClause *PartitionBy *",
        "PARTITION BY inside a TABLE argument (newer than BigQuery's parser)",
    ),
];

impl Cause {
    fn new(text: impl Into<String>, is_certain: bool) -> Cause {
        Cause {
            text: text.into(),
            is_certain,
        }
    }

    /// Whether googlesql-frontend can be asked for BigQuery's tree: LanguageOptionsProto has no
    /// macro expansion mode.
    pub fn googlesql_frontend_can_be_asked(&self) -> bool {
        self.text != MACRO_EXPANSION
    }
}

/// Whether `sql` has an entity type that is in only one of the corpus's and BigQuery's lists.
fn uses_disputed_type(sql: &str, corpus: &str, bigquery: &[&str]) -> bool {
    sql.split_whitespace().any(|word| {
        let is_word = |name: &str| name.trim().eq_ignore_ascii_case(word);
        corpus.split(',').any(is_word) != bigquery.iter().any(|name| is_word(name))
    })
}

pub fn needs_override(case: &Case) -> Option<Cause> {
    let config = &case.config;
    for (setting, corpus, bigquery) in [
        (
            "supported_generic_sub_entity_types",
            &config.generic_sub_entity_types,
            dialect::GENERIC_SUB_ENTITY_TYPES,
        ),
        (
            "supported_generic_entity_types",
            &config.generic_entity_types,
            dialect::GENERIC_ENTITY_TYPES,
        ),
    ] {
        if uses_disputed_type(&case.sql, corpus, bigquery) {
            return Some(Cause::new(setting, false));
        }
    }
    if config.macro_expansion_mode != "none" {
        return Some(Cause::new(MACRO_EXPANSION, false));
    }

    let lacking: Vec<String> = FEATURES
        .iter()
        .filter(|f| config.features.contains(f.name) && !f.enabled && !f.syntax_errors.is_empty())
        .map(|f| format!("+{}", f.name))
        .collect();
    if !lacking.is_empty() {
        return Some(Cause::new(
            format!("{} (BigQuery lacks)", lacking.join(", ")),
            false,
        ));
    }

    let recorded = case.expected.as_ref().map_or("", Expected::text);
    let missing = FEATURES.iter().find(|f| {
        f.enabled && !config.features.contains(f.name) && f.is_error_with(false, recorded)
    });
    if let Some(feature) = missing {
        // What a syntax error expected depends on more than the feature.
        let is_certain = !recorded.starts_with("ERROR: Syntax error: Expected ");
        return Some(Cause::new(
            format!("-{} (BigQuery has it)", feature.name),
            is_certain,
        ));
    }

    for keyword in dialect::reservable_keyword_names() {
        if config.reserved.contains(keyword) != dialect::reserves_keyword(keyword)
            && uses_word(&case.sql, keyword)
        {
            let text = format!("{} reserved differently", keyword.to_uppercase());
            return Some(Cause::new(text, *keyword != "qualify"));
        }
    }

    CONTRADICTED
        .iter()
        .find(|(file, pattern, _)| {
            wildcard(file, &case.file).is_some() && wildcard(pattern, recorded).is_some()
        })
        .map(|(_, _, why)| Cause::new(*why, true))
}
