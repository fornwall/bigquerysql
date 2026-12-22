use crate::bigquery::unicode::is_lowercase_or_other_letter;

/// The location a dataset gets when its creation names none.
pub const DEFAULT_DATASET_LOCATION: &str = "US";

/// Checks integer-range partitioning from `start` to `end` in steps of `interval`, which may
/// make 10,000 whole partitions. `Err` holds BigQuery's error message.
pub fn validate_range_partitions(start: i64, end: i64, interval: i64) -> Result<(), String> {
    const LIMIT: u64 = 10_000;
    if end <= start {
        return Err("End must be larger than start for range partition.".to_owned());
    }
    if interval <= 0 {
        return Err("Interval must be larger than 0 for range partition.".to_owned());
    }
    let partitions = end.abs_diff(start) / interval.unsigned_abs();
    if partitions > LIMIT {
        return Err(format!(
            "The number of possible partitions for range partitioning is {partitions}, exceeding \
             the limit of {LIMIT}."
        ));
    }
    Ok(())
}

/// The error BigQuery reports when a load or copy job's schema does not match the
/// destination table's; `detail` names the difference.
pub fn provided_schema_mismatch(
    dataset: impl std::fmt::Display,
    table: &str,
    detail: &str,
) -> String {
    format!("Provided Schema does not match Table {dataset}.{table}. {detail}")
}

/// Checks a primary or foreign key constraint name: at most 300 ASCII letters, digits
/// and underscores, not starting with a digit. `Err` holds BigQuery's error message.
pub fn validate_constraint_name(name: &str) -> Result<(), String> {
    let invalid = crate::bigquery::field_name::strictly_invalid_field_name(name);
    if name.len() > 300 || !name.is_ascii() {
        return Err(invalid);
    }
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return Err(invalid),
    }
    if characters.any(|c| !c.is_ascii_alphanumeric() && c != '_') {
        return Err(invalid);
    }
    Ok(())
}

/// The number `N` in a generated foreign key name `fk$N`; `None` for any other name.
pub fn derived_name_index(name: &str) -> Option<u64> {
    name.strip_prefix("fk$")?.parse().ok()
}

/// Checks a resource's labels: at most 64 of them, with unique keys that start with a
/// lower-case or uncased letter, and keys and values of at most 63 such letters,
/// digits, `_` and `-`. `Err` holds BigQuery's error message for the first violation.
pub fn validate_labels<K: AsRef<str>, V: AsRef<str>>(
    pairs: impl IntoIterator<Item = (K, V)>,
) -> Result<(), String> {
    let pairs: Vec<(K, V)> = pairs.into_iter().collect();
    if pairs.len() > 64 {
        return Err(
            "Too many labels on this resource. The maximum number of labels is 64.".to_owned(),
        );
    }
    let valid = |text: &str| text.chars().count() <= 63 && text.chars().all(is_label_character);
    let mut seen = std::collections::BTreeSet::new();
    for (key, value) in &pairs {
        let (key, value) = (key.as_ref(), value.as_ref());
        if key.is_empty() || !valid(key) || !key.starts_with(is_lowercase_or_other_letter) {
            return Err(format!("Label key \"{key}\" has invalid characters."));
        }
        if !seen.insert(key) {
            return Err(format!(
                "Label key \"{key}\" is not unique within this resource."
            ));
        }
        if !valid(value) {
            return Err(format!("Label value \"{value}\" has invalid characters."));
        }
    }
    Ok(())
}

pub(crate) fn is_label_character(c: char) -> bool {
    c == '_' || c == '-' || c.is_numeric() || is_lowercase_or_other_letter(c)
}

/// Where a Cloud KMS key name is set, which decides the forms it may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KmsKeyNameScope {
    /// A table's key, which may name a key version.
    Table,
    /// A dataset's default key, which must name a key without a version.
    DatasetDefault,
}

const KMS_CRYPTO_KEY_FORMAT: &str =
    "projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key]";

/// Checks that `name` has the form
/// `projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key]`, with a
/// trailing `/cryptoKeyVersions/[version]` allowed for a table; an empty name passes.
/// `Err` holds BigQuery's error message.
pub fn validate_kms_key_name(name: &str, scope: KmsKeyNameScope) -> Result<(), String> {
    if name.is_empty() {
        return Ok(());
    }
    let mut segments = name.split('/');
    let names_a_key = ["projects", "locations", "keyRings", "cryptoKeys"]
        .into_iter()
        .all(|keyword| {
            segments.next() == Some(keyword) && segments.next().is_some_and(|id| !id.is_empty())
        })
        && match (segments.next(), segments.next(), segments.next()) {
            (None, None, None) => true,
            (Some("cryptoKeyVersions"), Some(version), None) => {
                scope == KmsKeyNameScope::Table && !version.is_empty()
            }
            _ => false,
        };
    if names_a_key {
        return Ok(());
    }
    Err(match scope {
        KmsKeyNameScope::Table => format!(
            "KMS key should be in the following format: {KMS_CRYPTO_KEY_FORMAT}, \
             {KMS_CRYPTO_KEY_FORMAT}/cryptoKeyVersions/[version]"
        ),
        KmsKeyNameScope::DatasetDefault => {
            format!("KMS key should be in the following format: {KMS_CRYPTO_KEY_FORMAT}")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_letter_is_general_category_ll_or_lo_and_a_key_starts_with_one() {
        for (key, value, expected) in [
            ("é", "x", Ok(())),
            ("ω", "x", Ok(())),
            ("中", "x", Ok(())),
            ("aº", "x", Ok(())),
            ("a٣", "x", Ok(())),
            ("a²", "x", Ok(())),
            ("aⅻ", "x", Ok(())),
            ("k", "ω", Ok(())),
            ("k", "", Ok(())),
            ("É", "x", Err("Label key \"É\" has invalid characters.")),
            ("Ω", "x", Err("Label key \"Ω\" has invalid characters.")),
            ("aΩ", "x", Err("Label key \"aΩ\" has invalid characters.")),
            ("Ⅻ", "x", Err("Label key \"Ⅻ\" has invalid characters.")),
            ("ⅻ", "x", Err("Label key \"ⅻ\" has invalid characters.")),
            ("k", "É", Err("Label value \"É\" has invalid characters.")),
            ("k", "Ω", Err("Label value \"Ω\" has invalid characters.")),
            ("ǆ", "x", Ok(())),
            ("k", "ǆ", Ok(())),
            ("aⅫ", "x", Ok(())),
            ("a〇", "x", Ok(())),
            ("Ǆ", "x", Err("Label key \"Ǆ\" has invalid characters.")),
            ("ǅ", "x", Err("Label key \"ǅ\" has invalid characters.")),
            ("aǅ", "x", Err("Label key \"aǅ\" has invalid characters.")),
            ("k", "xǅ", Err("Label value \"xǅ\" has invalid characters.")),
            ("aʰ", "x", Err("Label key \"aʰ\" has invalid characters.")),
            ("k", "ʰ", Err("Label value \"ʰ\" has invalid characters.")),
            ("a々", "x", Err("Label key \"a々\" has invalid characters.")),
            ("aー", "x", Err("Label key \"aー\" has invalid characters.")),
            (
                "a\u{345}",
                "x",
                Err("Label key \"a\u{345}\" has invalid characters."),
            ),
            (
                "a\u{301}",
                "x",
                Err("Label key \"a\u{301}\" has invalid characters."),
            ),
            ("कु", "x", Err("Label key \"कु\" has invalid characters.")),
            ("का", "x", Err("Label key \"का\" has invalid characters.")),
            ("k", "कु", Err("Label value \"कु\" has invalid characters.")),
            ("aⓐ", "x", Err("Label key \"aⓐ\" has invalid characters.")),
            ("ⓐ", "x", Err("Label key \"ⓐ\" has invalid characters.")),
            ("〇", "x", Err("Label key \"〇\" has invalid characters.")),
            ("½", "x", Err("Label key \"½\" has invalid characters.")),
            ("٣", "x", Err("Label key \"٣\" has invalid characters.")),
        ] {
            assert_eq!(
                validate_labels([(key, value)]),
                expected.map_err(str::to_owned),
                "real_bigquery dry runs 2026-10-14 of `CREATE TABLE sq_scratch.zz_label_probe \
                 (a INT64) OPTIONS(labels=[('{key}','{value}')])` against bigquerytest-503519",
            );
        }
    }

    #[test]
    fn a_kms_key_name_passes_on_its_segment_keywords_alone() {
        for name in [
            "projects/p/locations/l/keyRings/r/cryptoKeys/k",
            "projects/p q/locations/l/keyRings/r/cryptoKeys/k",
            "projects/p/locations/l/keyRings/r q/cryptoKeys/k.z",
            "projects/p/locations/l q/keyRings/r/cryptoKeys/k",
            "projects/p/locations/l/keyRings/r/cryptoKeys/\u{e9}",
            "projects/p/locations/US/keyRings/r/cryptoKeys/k",
            "",
        ] {
            assert_eq!(
                validate_kms_key_name(name, KmsKeyNameScope::Table),
                Ok(()),
                "real_bigquery lets `{name}` past the format in `CREATE TABLE sq_scratch.t \
                 (a INT64) OPTIONS(kms_key_name = ...)`, to its location check or to no key"
            );
        }
        let long_key = format!(
            "projects/p/locations/l/keyRings/r/cryptoKeys/{}",
            "k".repeat(300)
        );
        assert_eq!(
            validate_kms_key_name(&long_key, KmsKeyNameScope::Table),
            Ok(()),
            "real_bigquery bounds no segment's length at the format"
        );
        let version = "projects/p/locations/l/keyRings/r/cryptoKeys/k/cryptoKeyVersions/v";
        assert_eq!(
            validate_kms_key_name(version, KmsKeyNameScope::Table),
            Ok(())
        );
        assert!(
            validate_kms_key_name(version, KmsKeyNameScope::DatasetDefault).is_err(),
            "real_bigquery rejects a key version as a dataset's default_kms_key_name"
        );
        assert_eq!(
            validate_kms_key_name(
                "projects/p/locations/l/keyRings/r/cryptoKeys/k",
                KmsKeyNameScope::DatasetDefault
            ),
            Ok(())
        );
    }
}
