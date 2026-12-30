use crate::bigquery::unicode::is_lowercase_or_other_letter;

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
    for (at, (key, value)) in pairs.iter().enumerate() {
        let (key, value) = (key.as_ref(), value.as_ref());
        if key.is_empty() || !valid(key) || !key.starts_with(is_lowercase_or_other_letter) {
            return Err(format!("Label key \"{key}\" has invalid characters."));
        }
        if pairs[..at]
            .iter()
            .any(|(earlier, _)| earlier.as_ref() == key)
        {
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

const KMS_CRYPTO_KEY_FORMAT: &str =
    "projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key]";

/// The location of the key that `name` names, or `None` if it does not name a key.
pub(crate) fn crypto_key_location(name: &str) -> Option<&str> {
    let mut parts = name.split('/');
    let mut location = None;
    for keyword in ["projects", "locations", "keyRings", "cryptoKeys"] {
        let id = (parts.next() == Some(keyword)).then(|| parts.next())??;
        if id.is_empty() {
            return None;
        }
        if keyword == "locations" {
            location = Some(id);
        }
    }
    location.filter(|_| parts.next().is_none())
}

/// Checks that the `default_kms_key_name` of a dataset is empty or has the form
/// `projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key]`. `Err` holds
/// BigQuery's error message.
pub fn validate_default_kms_key_name(name: &str) -> Result<(), String> {
    if name.is_empty() || crypto_key_location(name).is_some() {
        return Ok(());
    }
    Err(format!(
        "KMS key should be in the following format: {KMS_CRYPTO_KEY_FORMAT}"
    ))
}

/// As [`validate_default_kms_key_name`] for the key of a table, which may name a version.
pub(crate) fn validate_kms_key_name(name: &str) -> Result<(), String> {
    let names_a_version = |(key, version): (&str, &str)| {
        crypto_key_location(key).is_some() && !version.is_empty() && !version.contains('/')
    };
    if (name.rsplit_once("/cryptoKeyVersions/")).is_some_and(names_a_version) {
        return Ok(());
    }
    validate_default_kms_key_name(name).map_err(|message| {
        format!("{message}, {KMS_CRYPTO_KEY_FORMAT}/cryptoKeyVersions/[version]")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dry runs of `CREATE TABLE .. OPTIONS(labels=[('{key}','{value}')])`, 2026-10-14.
    #[test]
    fn a_label_letter_is_general_category_ll_or_lo_and_a_key_starts_with_one() {
        for key in ["é", "ω", "中", "aº", "a٣", "a²", "aⅻ", "ǆ", "aⅫ", "a〇"] {
            assert_eq!(validate_labels([(key, "x")]), Ok(()));
        }
        for value in ["ω", "", "ǆ"] {
            assert_eq!(validate_labels([("k", value)]), Ok(()));
        }
        for key in [
            "É", "Ω", "aΩ", "Ⅻ", "ⅻ", "Ǆ", "ǅ", "aǅ", "aʰ", "a々", "aー", "a\u{345}", "a\u{301}",
            "कु", "का", "aⓐ", "ⓐ", "〇", "½", "٣",
        ] {
            let message = format!("Label key \"{key}\" has invalid characters.");
            assert_eq!(validate_labels([(key, "x")]), Err(message));
        }
        for value in ["É", "Ω", "xǅ", "ʰ", "कु"] {
            let message = format!("Label value \"{value}\" has invalid characters.");
            assert_eq!(validate_labels([("k", value)]), Err(message));
        }
    }
}
