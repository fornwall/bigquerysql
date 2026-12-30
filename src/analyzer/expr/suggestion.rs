use crate::analyzer::is_internal_alias;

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
    let mut closest = None;
    for name in possible_names.filter(|name| !is_internal_alias(name)) {
        let cap = closest.map_or(maximum_distance, |(distance, _)| distance) + 1;
        let distance = capped_levenshtein_distance(mistyped_name.as_bytes(), name.as_bytes(), cap);
        if distance < cap && closest.is_none_or(|closest| (distance, name) < closest) {
            closest = Some((distance, name));
        }
    }
    closest.map(|(_, name)| name)
}

/// The edit distance, or `cap` where that is less. It fills only the cells of each row that a
/// distance below `cap` can come through.
fn capped_levenshtein_distance(left: &[u8], right: &[u8], cap: usize) -> usize {
    if left.len().abs_diff(right.len()) >= cap {
        return cap;
    }
    let mut row: Vec<usize> = (0..=right.len())
        .map(|distance| distance.min(cap))
        .collect();
    for (i, left) in (1_usize..).zip(left) {
        let start = i.saturating_sub(cap - 1).max(1);
        let end = right.len().min(i + cap - 1);
        let mut diagonal = row[start - 1];
        let mut lowest = if start == 1 { i.min(cap) } else { cap };
        row[start - 1] = lowest;
        for j in start..=end {
            let above = row[j];
            row[j] = (row[j - 1] + 1)
                .min(above + 1)
                .min(diagonal + usize::from(*left != right[j - 1]))
                .min(cap);
            lowest = lowest.min(row[j]);
            diagonal = above;
        }
        if lowest == cap {
            return cap;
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
    fn capped_distance_matches_full_distance() {
        let mut sequences = vec![Vec::new()];
        let mut generation = 0..1;
        for _ in 0..4 {
            let next = sequences.len();
            for index in generation {
                for byte in b"abc" {
                    let mut sequence = sequences[index].clone();
                    sequence.push(*byte);
                    sequences.push(sequence);
                }
            }
            generation = next..sequences.len();
        }
        for left in &sequences {
            for right in &sequences {
                let mut reference: Vec<_> = (0..=right.len()).collect();
                for (i, &left_byte) in left.iter().enumerate() {
                    let previous = reference.clone();
                    reference[0] = i + 1;
                    for (j, &right_byte) in right.iter().enumerate() {
                        reference[j + 1] = (reference[j] + 1)
                            .min(previous[j + 1] + 1)
                            .min(previous[j] + usize::from(left_byte != right_byte));
                    }
                }
                for cap in 0..=5 {
                    assert_eq!(
                        capped_levenshtein_distance(left, right, cap),
                        reference[right.len()].min(cap),
                        "{left:?} / {right:?}, cap {cap}",
                    );
                }
            }
        }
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
