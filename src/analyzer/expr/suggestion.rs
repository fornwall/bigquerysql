use crate::analyzer::is_internal_alias;
use crate::ascii::CaseInsensitiveName;

const MIN_SUGGESTION_LENGTH: usize = 3;

const MAX_THRESHOLD_LENGTH: usize = 300;

fn threshold_length(mistyped_name: &str) -> Option<usize> {
    (mistyped_name.len() >= MIN_SUGGESTION_LENGTH)
        .then(|| mistyped_name.len().min(MAX_THRESHOLD_LENGTH))
}

fn name_distance_threshold(mistyped_name: &str) -> Option<usize> {
    let len = threshold_length(mistyped_name)?;
    Some(if len < 5 { len / 2 } else { len / 5 + 2 })
}

pub(in crate::analyzer) fn closest_name<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let maximum_distance = name_distance_threshold(mistyped_name)?;
    closest_name_impl(
        mistyped_name,
        possible_names,
        maximum_distance,
        Letters::AsWritten,
    )
}

pub(in crate::analyzer) fn closest_enum_value<'a>(
    mistyped_value: &str,
    possible_names: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let maximum_distance = name_distance_threshold(mistyped_value)?;
    closest_name_impl(
        mistyped_value,
        possible_names,
        maximum_distance,
        Letters::Folded,
    )
}

pub(in crate::analyzer) fn closest_function_name<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let len = threshold_length(mistyped_name)?;
    let maximum_distance = len / 5 + 1;
    closest_name_impl(
        mistyped_name,
        possible_names,
        maximum_distance,
        Letters::AsWritten,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Letters {
    AsWritten,
    Folded,
}

impl Letters {
    fn differ(self, left: u8, right: u8) -> bool {
        match self {
            Letters::AsWritten => left != right,
            Letters::Folded => !left.eq_ignore_ascii_case(&right),
        }
    }

    fn orders_before(self, candidate: &str, best: &str) -> bool {
        match self {
            Letters::AsWritten => candidate < best,
            Letters::Folded => CaseInsensitiveName(candidate) < CaseInsensitiveName(best),
        }
    }
}

fn closest_name_impl<'a>(
    mistyped_name: &str,
    possible_names: impl Iterator<Item = &'a str>,
    maximum_distance: usize,
    letters: Letters,
) -> Option<String> {
    let capping_value = maximum_distance + 1;
    let mut min_edit_distance = capping_value;
    let mut closest: Option<&str> = None;
    let mut row = Vec::new();
    for name in possible_names {
        if is_internal_alias(name) {
            continue;
        }
        let edit_distance = capped_levenshtein_distance(
            mistyped_name.as_bytes(),
            name.as_bytes(),
            capping_value,
            letters,
            &mut row,
        );
        if edit_distance < min_edit_distance {
            min_edit_distance = edit_distance;
            closest = Some(name);
        } else if edit_distance == min_edit_distance
            && closest.is_some_and(|best| letters.orders_before(name, best))
        {
            closest = Some(name);
        }
    }
    closest.map(str::to_owned)
}

fn capped_levenshtein_distance(
    left: &[u8],
    right: &[u8],
    cap: usize,
    letters: Letters,
    row: &mut Vec<usize>,
) -> usize {
    if left.len().abs_diff(right.len()) >= cap {
        return cap;
    }
    let prefix = left
        .iter()
        .zip(right)
        .take_while(|(left, right)| !letters.differ(**left, **right))
        .count();
    let (left, right) = (&left[prefix..], &right[prefix..]);
    let suffix = left
        .iter()
        .rev()
        .zip(right.iter().rev())
        .take_while(|(left, right)| !letters.differ(**left, **right))
        .count();
    let (left, right) = (&left[..left.len() - suffix], &right[..right.len() - suffix]);
    let (shorter, longer) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    if shorter.is_empty() {
        return longer.len().min(cap);
    }
    row.clear();
    row.extend((0..=shorter.len()).map(|distance| distance.min(cap)));
    for (index, &byte) in longer.iter().enumerate() {
        let i = index + 1;
        let start = i.saturating_sub(cap - 1).max(1);
        let end = shorter.len().min(i.saturating_add(cap - 1));
        let mut diagonal = row[start - 1];
        row[start - 1] = if start == 1 { i.min(cap) } else { cap };
        let mut minimum = row[start - 1];
        for j in start..=end {
            let above = row[j];
            row[j] = (row[j - 1] + 1)
                .min(above + 1)
                .min(diagonal + usize::from(letters.differ(byte, shorter[j - 1])))
                .min(cap);
            diagonal = above;
            minimum = minimum.min(row[j]);
        }
        if minimum == cap {
            return cap;
        }
        if end < shorter.len() {
            row[end + 1] = cap;
        }
    }
    row[shorter.len()]
}

#[cfg(test)]
mod tests {
    use super::{
        Letters, MAX_THRESHOLD_LENGTH, capped_levenshtein_distance, closest_enum_value,
        closest_function_name, closest_name,
    };

    fn closest(mistyped: &str, names: &[&str]) -> Option<String> {
        closest_name(mistyped, names.iter().copied())
    }

    fn closest_function(mistyped: &str, names: &[&str]) -> Option<String> {
        closest_function_name(mistyped, names.iter().copied())
    }

    #[test]
    fn name_suggestions_follow_length_based_thresholds() {
        assert_eq!(closest("ke", &["key1", "ke1"]), None);
        assert_eq!(closest("kez", &["key"]), Some("key".to_string()));
        assert_eq!(closest("kee", &["key1"]), None);
        assert_eq!(closest("key2", &["key1"]), Some("key1".to_string()));
        assert_eq!(closest("abcd", &["abxy"]), Some("abxy".to_string()));
        assert_eq!(closest("abcd", &["axyz"]), None);
        assert_eq!(closest("abcde", &["axyzw"]), None);
        assert_eq!(closest("abcde", &["abxyz"]), Some("abxyz".to_string()));
        assert_eq!(
            closest("abcdefghij", &["abcdefwxyz"]),
            Some("abcdefwxyz".to_string())
        );
        assert_eq!(closest("abcdefghij", &["abcdevwxyz"]), None);
    }

    #[test]
    fn enum_value_suggestions_are_case_insensitive_and_match_the_service() {
        let rounding_mode = ["ROUND_HALF_AWAY_FROM_ZERO", "ROUND_HALF_EVEN"];
        let suggest = |mistyped: &str| closest_enum_value(mistyped, rounding_mode.iter().copied());
        for mistyped in [
            "ROUND_HALF_UP",
            "ROUND_HALF_DOWN",
            "ROUND_HALF_TO_EVEN",
            "ROUND_HALF_EVE",
            " ROUND_HALF_EVEN",
            "round_half_even",
        ] {
            assert_eq!(
                suggest(mistyped).as_deref(),
                Some("ROUND_HALF_EVEN"),
                "BigQuery 2026-08-10: SELECT ROUND(NUMERIC '1.5', 0, {mistyped:?})"
            );
        }
        assert_eq!(
            suggest("ROUND_HALF_AWAY_FROM_ZER").as_deref(),
            Some("ROUND_HALF_AWAY_FROM_ZERO")
        );
        for mistyped in [
            "NOT_A_MODE",
            "ROUNDING_MODE_UNSPECIFIED",
            "ROUND_UP",
            "ROUND_DOWN",
            "ROUND_CEILING",
            "ROUND_FLOOR",
            "ROUND_UNNECESSARY",
            "ROUND",
            "X",
            "",
        ] {
            assert_eq!(
                suggest(mistyped),
                None,
                "BigQuery 2026-08-10: SELECT ROUND(NUMERIC '1.5', 0, {mistyped:?})"
            );
        }
        assert_eq!(closest("round_half_even", &rounding_mode), None);
    }

    #[test]
    fn bigquery_function_suggestions_exclude_the_threshold_itself() {
        assert_eq!(closest_function("ifx", &["if"]), Some("if".to_string()));
        assert_eq!(closest_function("summ", &["sum"]), Some("sum".to_string()));
        assert_eq!(
            closest_function("lcase", &["last"]),
            Some("last".to_string())
        );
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

        for len in [MAX_THRESHOLD_LENGTH, 3_000, 20_000] {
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
    fn long_identifiers_trim_common_prefixes_and_suffixes() {
        let mut row = Vec::new();
        let mistyped = "a".repeat(100_000);
        let mut candidate = mistyped.clone();
        for offset in [0, 50_000, 99_999] {
            candidate.replace_range(offset..=offset, "b");
            assert_eq!(
                capped_levenshtein_distance(
                    mistyped.as_bytes(),
                    candidate.as_bytes(),
                    63,
                    Letters::AsWritten,
                    &mut row,
                ),
                1,
            );
            assert_eq!(row.len(), 2);
            candidate.replace_range(offset..=offset, "a");
        }
    }

    #[test]
    fn capped_distance_matches_full_distance() {
        let mut sequences = vec![Vec::new()];
        let mut generation = 0..1;
        for _ in 0..4 {
            let next = sequences.len();
            for index in generation {
                for byte in b"aAb" {
                    let mut sequence = sequences[index].clone();
                    sequence.push(*byte);
                    sequences.push(sequence);
                }
            }
            generation = next..sequences.len();
        }
        let mut row = Vec::new();
        for letters in [Letters::AsWritten, Letters::Folded] {
            for left in &sequences {
                for right in &sequences {
                    let mut reference: Vec<_> = (0..=right.len()).collect();
                    for (i, &left_byte) in left.iter().enumerate() {
                        let previous = reference.clone();
                        reference[0] = i + 1;
                        for (j, &right_byte) in right.iter().enumerate() {
                            reference[j + 1] = (reference[j] + 1).min(previous[j + 1] + 1).min(
                                previous[j] + usize::from(letters.differ(left_byte, right_byte)),
                            );
                        }
                    }
                    for cap in 0..=5 {
                        assert_eq!(
                            capped_levenshtein_distance(left, right, cap, letters, &mut row),
                            reference[right.len()].min(cap),
                            "{left:?} / {right:?}, cap {cap}, folded {}",
                            letters == Letters::Folded,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn closest_name_is_case_sensitive_skips_internal_aliases_and_breaks_ties_lexicographically() {
        assert_eq!(closest("key1", &["KEY1"]), None);
        assert_eq!(closest("key1", &["Key1"]), Some("Key1".to_string()));
        assert_eq!(closest("$col2", &["$col1"]), None);
        assert_eq!(closest("keyx", &["keyb", "keya"]), Some("keya".to_string()));
        assert_eq!(closest("keyx", &["keya", "keyb"]), Some("keya".to_string()));
    }
}
