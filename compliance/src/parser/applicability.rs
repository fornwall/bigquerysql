use crate::feature::LanguageFeature;
use crate::harness::word::uses_word;
use crate::parser::corpus::{Case, Config, Expected};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverrideReason {
    FeatureBigQueryLacks(Vec<LanguageFeature>),
    GateErrorForFeatureBigQueryHas(LanguageFeature),
    NarrowedExpectationSetForFeatureBigQueryHas(LanguageFeature),
    KeywordReservation {
        keyword: &'static str,
        corpus_reserves: bool,
    },
    CorpusOnlyConfig(&'static str),
    RecordingContradictedByTheService(&'static str),
    ConstructBigQueryLacks(&'static str),
    GrammarNewerThanTheService(&'static str),
    ServiceDiagnosticDiffers(&'static str),
}

impl OverrideReason {
    pub fn is_precise(&self) -> bool {
        match self {
            OverrideReason::KeywordReservation { keyword, .. } => *keyword != "qualify",
            OverrideReason::GateErrorForFeatureBigQueryHas(_)
            | OverrideReason::NarrowedExpectationSetForFeatureBigQueryHas(_)
            | OverrideReason::RecordingContradictedByTheService(_)
            | OverrideReason::ConstructBigQueryLacks(_)
            | OverrideReason::GrammarNewerThanTheService(_) => true,
            OverrideReason::ServiceDiagnosticDiffers(_) => true,
            OverrideReason::FeatureBigQueryLacks(_) | OverrideReason::CorpusOnlyConfig(_) => false,
        }
    }

    pub fn googlesql_frontend_can_be_asked(&self) -> bool {
        match self {
            OverrideReason::FeatureBigQueryLacks(_)
            | OverrideReason::GateErrorForFeatureBigQueryHas(_)
            | OverrideReason::NarrowedExpectationSetForFeatureBigQueryHas(_)
            | OverrideReason::RecordingContradictedByTheService(_)
            | OverrideReason::ConstructBigQueryLacks(_)
            | OverrideReason::GrammarNewerThanTheService(_)
            | OverrideReason::KeywordReservation { .. } => true,
            OverrideReason::ServiceDiagnosticDiffers(_) => true,
            OverrideReason::CorpusOnlyConfig(what) => *what != MACRO_EXPANSION,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            OverrideReason::FeatureBigQueryLacks(features) => {
                let each: Vec<String> = features
                    .iter()
                    .map(|f| format!("{} ({})", f.upstream_name(), f.info().note))
                    .collect();
                format!("recorded with {}, which BigQuery lacks", each.join("; "))
            }
            OverrideReason::GateErrorForFeatureBigQueryHas(f) => format!(
                "recorded without {}, so its output is that feature's gate error; \
                 BigQuery has it ({})",
                f.upstream_name(),
                f.info().note,
            ),
            OverrideReason::NarrowedExpectationSetForFeatureBigQueryHas(f) => format!(
                "recorded without {}, so its expected-token set is missing the operators that \
                 feature admits; BigQuery has it ({})",
                f.upstream_name(),
                f.info().note,
            ),
            OverrideReason::KeywordReservation {
                keyword,
                corpus_reserves,
            } => format!(
                "input uses {}, which the corpus {} and BigQuery {}",
                keyword.to_uppercase(),
                if *corpus_reserves {
                    "reserves"
                } else {
                    "does not reserve"
                },
                if *corpus_reserves { "does not" } else { "does" },
            ),
            OverrideReason::CorpusOnlyConfig(what) if *what == MACRO_EXPANSION => format!(
                "recorded under {what}, the one axis of the corpus's configuration nothing here \
                 can be asked about: `LanguageOptionsProto` carries no `macro_expansion_mode` \
                 field, so neither this port nor googlesql-frontend takes a value for it"
            ),
            OverrideReason::CorpusOnlyConfig(what) => format!(
                "recorded under a `{what}` list the corpus picks per file, which is not the set \
                 `product::supports_generic_{}entity_type` names for BigQuery — the request \
                 googlesql-frontend is asked carries BigQuery's",
                if *what == GENERIC_SUB_ENTITY_TYPES {
                    "sub_"
                } else {
                    ""
                },
            ),
            OverrideReason::RecordingContradictedByTheService(what) => format!(
                "build drift, not configuration: the vendored recording of {what} is \
                 contradicted by both the live service and \
                 googlesql-frontend"
            ),
            OverrideReason::ConstructBigQueryLacks(what) => format!(
                "not configuration and not drift: {what} is in the grammar at both GoogleSQL \
                 vintages and the service is the lone dissenter, so there is no feature to \
                 name and no build to catch up"
            ),
            OverrideReason::GrammarNewerThanTheService(what) => format!(
                "not configuration: {what} arrived in GoogleSQL's grammar with the pinned \
                 vintage, and a dry run finds the service's parser without it, so the recording \
                 answers a question about a newer language than the one BigQuery runs"
            ),
            OverrideReason::ServiceDiagnosticDiffers(what) => format!(
                "live BigQuery rejects the same input with a different diagnostic for {what}"
            ),
        }
    }

    pub fn bucket(&self) -> String {
        match self {
            OverrideReason::FeatureBigQueryLacks(features) => {
                let names: Vec<&str> = features.iter().map(|f| f.upstream_name()).collect();
                format!("+{} (BigQuery lacks)", names.join(", +"))
            }
            OverrideReason::GateErrorForFeatureBigQueryHas(f) => {
                format!("gate error for {} (BigQuery has it)", f.upstream_name())
            }
            OverrideReason::NarrowedExpectationSetForFeatureBigQueryHas(f) => {
                format!(
                    "expected-token set for {} (BigQuery has it)",
                    f.upstream_name()
                )
            }
            OverrideReason::KeywordReservation { keyword, .. } => {
                format!("{} reserved differently", keyword.to_uppercase())
            }
            OverrideReason::CorpusOnlyConfig(what) => (*what).to_string(),
            OverrideReason::RecordingContradictedByTheService(what) => {
                format!("{what} (vendored build drift, not configuration)")
            }
            OverrideReason::ConstructBigQueryLacks(what) => {
                format!("{what} (GoogleSQL has it, BigQuery does not)")
            }
            OverrideReason::GrammarNewerThanTheService(what) => {
                format!("{what} (newer than the service's parser)")
            }
            OverrideReason::ServiceDiagnosticDiffers(what) => {
                format!("{what} (measured BigQuery diagnostic)")
            }
        }
    }
}

pub const GENERIC_ENTITY_TYPES: &str = "supported_generic_entity_types";
pub const GENERIC_SUB_ENTITY_TYPES: &str = "supported_generic_sub_entity_types";
const MACRO_EXPANSION: &str = "macro expansion";

/// A recorded syntax error the live service words differently, keyed on the
/// corpus file, the recording's opening and the measured reply's opening.
struct ServiceDiagnostic {
    file_prefix: &'static str,
    recorded: &'static str,
    measured: &'static str,
    what: &'static str,
}

const SERVICE_DIAGNOSTICS: &[ServiceDiagnostic] = &[
    ServiceDiagnostic {
        file_prefix: "graph_",
        recorded: "ERROR: Syntax error: Unexpected ",
        measured: "ERROR: Syntax error: Expected keyword INSERT or keyword REMOVE or keyword \
                   RETURN or keyword SET but got ",
        what: "the GQL operation block's expected-token set",
    },
    ServiceDiagnostic {
        file_prefix: "dml_update.test",
        recorded: "ERROR: Syntax error: Expected keyword SET but got ",
        measured: "ERROR: Syntax error: Unexpected ",
        what: "an UPDATE without its SET clause",
    },
];

pub fn verified_diagnostic_override(
    case: &Case,
    verified: &crate::harness::ledger::Verified,
) -> Option<OverrideReason> {
    let Some(Expected::Error { message, .. }) = &case.expected else {
        return None;
    };
    let crate::harness::ledger::Verified::Rejects(measured) = verified else {
        return None;
    };
    SERVICE_DIAGNOSTICS
        .iter()
        .find(|rule| {
            case.file.starts_with(rule.file_prefix)
                && message.starts_with(rule.recorded)
                && measured.starts_with(rule.measured)
        })
        .map(|rule| OverrideReason::ServiceDiagnosticDiffers(rule.what))
}

fn narrowed_expectation_set(case: &Case) -> Option<LanguageFeature> {
    const NARROWED: &str = r#"ERROR: Syntax error: Expected "=" but got "#;
    let Some(Expected::Error {
        message,
        position: Some(position),
        ..
    }) = &case.expected
    else {
        return None;
    };
    if !message.starts_with(NARROWED) {
        return None;
    }
    at_options_entry_operator(&case.sql, position)
        .then_some(LanguageFeature::EnableAlterArrayOptions)
}

fn at_options_entry_operator(sql: &str, position: &str) -> bool {
    let Some(at) = byte_offset(sql, position) else {
        return false;
    };
    let bytes = sql.as_bytes();
    let is_name_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = at;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    let name_end = i;
    while i > 0 && is_name_byte(bytes[i - 1]) {
        i -= 1;
    }
    if i == name_end {
        return false;
    }
    let name_start = i;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    if i == 0 || !matches!(bytes[i - 1], b'(' | b',') {
        return false;
    }
    let depth = sql[..name_start]
        .bytes()
        .filter(|b| matches!(b, b'(' | b')'))
        .fold(0i32, |d, b| if b == b'(' { d + 1 } else { d - 1 });
    depth > 0
}

fn at_second_join_condition(sql: &str, position: &str) -> bool {
    let Some(at) = byte_offset(sql, position) else {
        return false;
    };
    if !word_at(sql, at, "on") && !word_at(sql, at, "using") {
        return false;
    }
    let Some(join) = last_word_before(sql, at, "join") else {
        return false;
    };
    let mut before = &sql[..join];
    loop {
        let trimmed = before.trim_end();
        let head = word_head(trimmed, |c| c.is_ascii_alphanumeric() || c == '_');
        if !matches!(
            trimmed[head..].to_ascii_lowercase().as_str(),
            "natural" | "inner" | "left" | "right" | "full" | "outer" | "cross" | "hash" | "lookup"
        ) {
            break;
        }
        before = &trimmed[..head];
    }
    if before.trim_end().ends_with("|>") {
        return false;
    }
    let between = &sql[join + "join".len()..at];
    uses_word(between, "on") || uses_word(between, "using")
}

fn word_at(sql: &str, at: usize, word: &str) -> bool {
    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = sql.as_bytes();
    let end = at + word.len();
    sql.get(at..end)
        .is_some_and(|w| w.eq_ignore_ascii_case(word))
        && (at == 0 || !is_word_byte(bytes[at - 1]))
        && (end == sql.len() || !is_word_byte(bytes[end]))
}

fn word_head(s: &str, is_word_char: impl Fn(char) -> bool) -> usize {
    s.char_indices()
        .rfind(|&(_, c)| !is_word_char(c))
        .map_or(0, |(i, c)| i + c.len_utf8())
}

fn last_word_before(sql: &str, at: usize, word: &str) -> Option<usize> {
    (0..at).rev().find(|&i| word_at(sql, i, word))
}

fn byte_offset(sql: &str, position: &str) -> Option<usize> {
    let (line, column) = position.split_once(':')?;
    let (line, column): (usize, usize) = (line.parse().ok()?, column.parse().ok()?);
    if line == 0 || column == 0 {
        return None;
    }
    let mut start = 0;
    for _ in 1..line {
        start += sql[start..].find('\n')? + 1;
    }
    let rest = &sql[start..];
    let rest = rest.split_once('\n').map_or(rest, |(head, _)| head);
    if rest.contains('\t') {
        return None;
    }
    rest.char_indices().nth(column - 1).map(|(i, _)| start + i)
}

const ENTITY_TYPE_INTRODUCERS: &[&str] = &[
    "create",
    "alter",
    "drop",
    "replace",
    "temp",
    "temporary",
    "public",
    "private",
];
const SUB_ENTITY_TYPE_INTRODUCERS: &[&str] = &["add", "alter", "drop"];

fn disputed_types(corpus: &str, bigquery: &[&str]) -> BTreeSet<String> {
    let listed: BTreeSet<String> = corpus
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let ours: BTreeSet<String> = bigquery
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    listed.symmetric_difference(&ours).cloned().collect()
}

fn word_before(sql: &str, at: usize) -> &str {
    let bytes = sql.as_bytes();
    let mut end = at;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    &sql[start..end]
}

fn writes_generic_type(sql: &str, name: &str, introducers: &[&str]) -> bool {
    let lower = sql.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    lower.match_indices(name).any(|(at, _)| {
        let after = at + name.len();
        (at == 0 || !is_word_byte(bytes[at - 1]))
            && (after == bytes.len() || !is_word_byte(bytes[after]))
            && introducers.contains(&word_before(&lower, at))
    })
}

fn generic_type_axis(sql: &str, config: &Config) -> Option<&'static str> {
    let axes: [(&'static str, &str, &[&str], &[&str]); 2] = [
        (
            GENERIC_SUB_ENTITY_TYPES,
            &config.generic_sub_entity_types,
            bigquerysql::dialect::GENERIC_SUB_ENTITY_TYPES,
            SUB_ENTITY_TYPE_INTRODUCERS,
        ),
        (
            GENERIC_ENTITY_TYPES,
            &config.generic_entity_types,
            bigquerysql::dialect::GENERIC_ENTITY_TYPES,
            ENTITY_TYPE_INTRODUCERS,
        ),
    ];
    axes.into_iter()
        .find(|(_, corpus, bigquery, introducers)| {
            disputed_types(corpus, bigquery)
                .iter()
                .any(|name| writes_generic_type(sql, name, introducers))
        })
        .map(|(what, _, _, _)| what)
}

fn has_parser_gate(feature: LanguageFeature) -> bool {
    !feature.info().gate_errors.is_empty()
}

pub fn needs_override(case: &Case) -> Option<OverrideReason> {
    if let Some(axis) = generic_type_axis(&case.sql, &case.config) {
        return Some(OverrideReason::CorpusOnlyConfig(axis));
    }
    if case.config.macro_expansion_mode != "none" {
        return Some(OverrideReason::CorpusOnlyConfig(MACRO_EXPANSION));
    }

    let missing: Vec<LanguageFeature> = case
        .config
        .features
        .iter()
        .copied()
        .filter(|f| has_parser_gate(*f) && !f.enabled())
        .collect();
    if !missing.is_empty() {
        return Some(OverrideReason::FeatureBigQueryLacks(missing));
    }

    if let Some(Expected::Error { message, .. }) = &case.expected {
        let bare = message.strip_prefix("ERROR: ").unwrap_or(message);
        for info in crate::feature::FEATURES {
            if !info.feature.enabled() || case.config.features.contains(&info.feature) {
                continue;
            }
            if info.gate_errors.iter().any(|gate| bare.contains(gate)) {
                return Some(OverrideReason::GateErrorForFeatureBigQueryHas(info.feature));
            }
        }
    }

    const CONSECUTIVE_ON_GATE: &str = "ERROR: Syntax error: Expected end of input but got keyword ";
    if let Some(Expected::Error {
        message,
        position: Some(position),
        ..
    }) = &case.expected
        && matches!(
            message.strip_prefix(CONSECUTIVE_ON_GATE),
            Some("ON" | "USING")
        )
        && LanguageFeature::AllowConsecutiveOn.enabled()
        && !case
            .config
            .features
            .contains(&LanguageFeature::AllowConsecutiveOn)
        && at_second_join_condition(&case.sql, position)
    {
        return Some(OverrideReason::GateErrorForFeatureBigQueryHas(
            LanguageFeature::AllowConsecutiveOn,
        ));
    }

    if let Some(feature) = narrowed_expectation_set(case)
        && feature.enabled()
        && !case.config.features.contains(&feature)
    {
        return Some(OverrideReason::NarrowedExpectationSetForFeatureBigQueryHas(
            feature,
        ));
    }

    for keyword in bigquerysql::dialect::reservable_keyword_names()
        .iter()
        .copied()
    {
        let corpus_reserves = case.config.reserved.contains(keyword);
        if corpus_reserves != bigquerysql::dialect::reserves_keyword(keyword)
            && uses_word(&case.sql, keyword)
        {
            return Some(OverrideReason::KeywordReservation {
                keyword,
                corpus_reserves,
            });
        }
    }

    const GQL_LINEAR_OPS: &str = "ERROR: Syntax error: Expected keyword INSERT or keyword REMOVE \
                                  or keyword RETURN or keyword SET but got ";
    if let Some(Expected::Error { message, .. }) = &case.expected
        && message.starts_with(GQL_LINEAR_OPS)
    {
        return Some(OverrideReason::GrammarNewerThanTheService(
            "the GQL SET and REMOVE statements' expected-token set",
        ));
    }

    if records_a_delete_using_clause(case) {
        return Some(OverrideReason::GrammarNewerThanTheService(
            "the DELETE USING clause",
        ));
    }
    if let Some(Expected::Tree(tree)) = &case.expected
        && records_table_argument_partition(tree)
    {
        return Some(OverrideReason::GrammarNewerThanTheService(
            "PARTITION BY inside a TABLE argument",
        ));
    }

    None
}

fn records_table_argument_partition(tree: &str) -> bool {
    let mut table_indent = None;
    for line in tree.lines() {
        let node = line.trim_start();
        let indent = line.len() - node.len();
        if let Some(parent) = table_indent {
            if indent == parent + 2 && node.starts_with("PartitionBy ") {
                return true;
            }
            if indent <= parent {
                table_indent = None;
            }
        }
        if node.starts_with("TableClause ") {
            table_indent = Some(indent);
        }
    }
    false
}

fn records_a_delete_using_clause(case: &Case) -> bool {
    match &case.expected {
        Some(Expected::Tree(dump)) => dump
            .lines()
            .any(|line| line.trim_start().starts_with("DeleteUsingClause ")),
        Some(Expected::Error { .. }) => {
            let sql = case.sql.trim_start();
            if !word_at(sql, 0, "delete") {
                return false;
            }
            let before_where = (0..sql.len())
                .find(|&at| word_at(sql, at, "where"))
                .map_or(sql, |at| &sql[..at]);
            uses_word(before_where, "using")
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OverrideReason, at_second_join_condition, records_table_argument_partition,
        verified_diagnostic_override,
    };
    use crate::harness::ledger::Verified;
    use crate::parser::corpus::{Case, Config, Expected, Mode};

    fn update_case(file: &str, recorded: &str) -> Case {
        Case {
            file: file.to_string(),
            sql: "update T\nwhere true\n".to_string(),
            substitution: None,
            occurrence: 1,
            mode: Mode::Statement,
            show_location_text: false,
            config: Config::default(),
            expected: Some(Expected::error(recorded)),
        }
    }

    #[test]
    fn the_missing_set_diagnostic_needs_its_file_recording_and_measured_reply() {
        let recorded = "ERROR: Syntax error: Expected keyword SET but got keyword WHERE [at 2:1]";
        let measured =
            Verified::Rejects("ERROR: Syntax error: Unexpected keyword WHERE [at 2:1]".to_string());
        assert_eq!(
            verified_diagnostic_override(&update_case("dml_update.test", recorded), &measured),
            Some(OverrideReason::ServiceDiagnosticDiffers(
                "an UPDATE without its SET clause"
            )),
        );
        for case in [
            update_case("dml_delete.test", recorded),
            update_case(
                "dml_update.test",
                "ERROR: Syntax error: Unexpected keyword WHERE [at 2:1]",
            ),
        ] {
            assert_eq!(verified_diagnostic_override(&case, &measured), None);
        }
        let case = update_case("dml_update.test", recorded);
        for verified in [Verified::Accepts, Verified::Rejects(recorded.to_string())] {
            assert_eq!(verified_diagnostic_override(&case, &verified), None);
        }
    }

    #[test]
    fn table_argument_partitioning_requires_a_direct_table_clause_child() {
        assert!(records_table_argument_partition(
            "TVFArgument [0-1]\n  TableClause [0-1]\n    PartitionBy [0-1]\n"
        ));
        for tree in [
            "TVFArgument [0-1]\n  TableClause [0-1]\n    OrderBy [0-1]\n",
            "TVFArgument [0-1]\n  TableClause [0-1]\n  PartitionBy [0-1]\n",
            "TVFArgument [0-1]\n  TableClause [0-1]\n    Query [0-1]\n      PartitionBy [0-1]\n",
            "TVFArgument [0-1]\n  FunctionCall [0-1]\n    PartitionBy [0-1]\n",
        ] {
            assert!(!records_table_argument_partition(tree));
        }
    }

    #[test]
    fn a_second_join_condition_is_recognized_past_a_multibyte_literal() {
        assert!(at_second_join_condition(
            "select 1 from a join b on '€' on z",
            "1:31"
        ));
    }

    #[test]
    fn a_multibyte_name_before_the_join_is_classified_never_panicked_on() {
        assert!(at_second_join_condition(
            "select 1 from té join b on x on y",
            "1:30"
        ));
    }
}
