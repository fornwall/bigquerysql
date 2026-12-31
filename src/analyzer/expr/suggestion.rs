use super::*;

const MAX_THRESHOLD_LENGTH: usize = 300;

/// The name closest to `mistyped_name`, which has to have three bytes or more.
pub(crate) fn closest_name<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let maximum_distance = match mistyped_name.len().min(MAX_THRESHOLD_LENGTH) {
        0..3 => return None,
        len @ 3..5 => len / 2,
        len => len / 5 + 2,
    };
    closest(mistyped_name, possible_names, maximum_distance)
}

pub(crate) fn closest_function_name<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let maximum_distance = mistyped_name.len().min(MAX_THRESHOLD_LENGTH) / 5 + 1;
    closest(mistyped_name, possible_names, maximum_distance)
}

/// The name at the smallest edit distance, at most `maximum_distance`; of several, the first in
/// alphabetical order.
fn closest<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
    maximum_distance: usize,
) -> Option<&'a str> {
    possible_names
        .filter(|name| !is_internal_alias(name))
        .filter(|name| mistyped_name.len().abs_diff(name.len()) <= maximum_distance)
        .map(|name| {
            (
                levenshtein_distance(mistyped_name.as_bytes(), name.as_bytes()),
                name,
            )
        })
        .filter(|(distance, _)| *distance <= maximum_distance)
        .min()
        .map(|(_, name)| name)
}

fn levenshtein_distance(left: &[u8], right: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (i, left) in (1..).zip(left) {
        let mut diagonal = std::mem::replace(&mut row[0], i);
        for (j, right) in (1..).zip(right) {
            let above = row[j];
            row[j] = (diagonal + usize::from(left != right))
                .min(above + 1)
                .min(row[j - 1] + 1);
            diagonal = above;
        }
    }
    row[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closest<'a>(mistyped: &str, names: &[&'a str]) -> Option<&'a str> {
        closest_name(mistyped, names.iter().copied())
    }

    fn closest_function<'a>(mistyped: &str, names: &[&'a str]) -> Option<&'a str> {
        closest_function_name(mistyped, names.iter().copied())
    }

    #[test]
    fn name_suggestions_follow_length_based_thresholds() {
        assert_eq!(closest("ke", &["key1", "ke1"]), None);
        assert_eq!(closest("kez", &["key"]), Some("key"));
        assert_eq!(closest("kee", &["key1"]), None);
        assert_eq!(closest("key2", &["key1"]), Some("key1"));
        assert_eq!(closest("abcd", &["abxy"]), Some("abxy"));
        assert_eq!(closest("abcd", &["axyz"]), None);
        assert_eq!(closest("abcde", &["axyzw"]), None);
        assert_eq!(closest("abcde", &["abxyz"]), Some("abxyz"));
        assert_eq!(closest("abcdefghij", &["abcdefwxyz"]), Some("abcdefwxyz"));
        assert_eq!(closest("abcdefghij", &["abcdevwxyz"]), None);
    }

    #[test]
    fn function_suggestions_have_no_minimum_length_and_exclude_the_threshold_itself() {
        assert_eq!(closest_function("f", &["if"]), Some("if"));
        assert_eq!(closest_function("zz", &["ln"]), None);
        assert_eq!(closest_function("ifx", &["if"]), Some("if"));
        assert_eq!(closest_function("summ", &["sum"]), Some("sum"));
        assert_eq!(closest_function("lcase", &["last"]), Some("last"));
        assert_eq!(closest_function("acse", &["acos"]), None);
        assert_eq!(closest_function("ucase", &["acos"]), None);
    }

    #[test]
    fn name_suggestion_threshold_stops_growing_at_300_bytes() {
        let suggests = |len: usize, distance: usize| {
            let mistyped = "a".repeat(len);
            let candidate = format!("{}{}", "a".repeat(len - distance), "b".repeat(distance));
            closest(&mistyped, &[candidate.as_str()]).is_some()
        };

        for len in [MAX_THRESHOLD_LENGTH, 3_000] {
            let threshold = MAX_THRESHOLD_LENGTH / 5 + 2;
            assert!(
                suggests(len, threshold),
                "length {len}, threshold {threshold}"
            );
            assert!(
                !suggests(len, threshold + 1),
                "length {len}, threshold {threshold}"
            );
        }

        assert!(suggests(295, 61));
        assert!(!suggests(295, 62));
    }

    #[test]
    fn closest_name_is_case_sensitive_skips_internal_aliases_and_breaks_ties_lexicographically() {
        assert_eq!(closest("key1", &["KEY1"]), None);
        assert_eq!(closest("key1", &["Key1"]), Some("Key1"));
        assert_eq!(closest("$col2", &["$col1"]), None);
        assert_eq!(closest("keyx", &["keyb", "keya"]), Some("keya"));
        assert_eq!(closest("keyx", &["keya", "keyb"]), Some("keya"));
    }
}
