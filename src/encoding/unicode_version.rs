//! BigQuery's character classes and case mappings follow Unicode 17, while
//! `char`'s follow the toolchain's newer data. Every `char` predicate that moved
//! with Unicode 18 moved only on scalars that Unicode 17 left unassigned, so
//! excluding those keeps the toolchain's predicates at Unicode 17.

/// Scalars unassigned in Unicode 17.0.0 and assigned in 18.0.0, from the two
/// versions' UnicodeData.txt.
#[rustfmt::skip]
const ASSIGNED_AFTER_UNICODE_17: &[(u32, u32)] = &[
    (0x558, 0x558), (0x58B, 0x58C), (0x5C8, 0x5C9), (0xB53, 0xB54), (0x1ADE, 0x1ADF),
    (0x1AEC, 0x1AF0), (0x208F, 0x208F), (0x209D, 0x209F), (0x20C2, 0x20C4), (0x2E60, 0x2E63),
    (0xA7DD, 0xA7DD), (0xA7E2, 0xA7E2), (0xAB6C, 0xAB6D), (0x107BB, 0x107BF), (0x10EC9, 0x10ECF),
    (0x10ED9, 0x10EEE), (0x10EF0, 0x10EF9), (0x11B0A, 0x11B0A), (0x11DF0, 0x11DF1),
    (0x1246F, 0x1246F), (0x12475, 0x1247F), (0x12550, 0x12686), (0x18CD6, 0x18CDA),
    (0x18D1F, 0x18D20), (0x18E00, 0x19191), (0x191A0, 0x191D2), (0x1B123, 0x1B128),
    (0x1B168, 0x1B168), (0x1CED2, 0x1CED4), (0x1CEDD, 0x1CEDF), (0x1CEF1, 0x1CEFD),
    (0x1D127, 0x1D128), (0x1D1EB, 0x1D1FF), (0x1D250, 0x1D281), (0x1D6A6, 0x1D6A6),
    (0x1DB00, 0x1DB1C), (0x1DF1F, 0x1DF24), (0x1DF2B, 0x1DF81), (0x1DF90, 0x1DF96),
    (0x1DFCD, 0x1DFFF), (0x1F1AE, 0x1F1AE), (0x1F6D9, 0x1F6D9), (0x1F7DA, 0x1F7DB),
    (0x1F7F1, 0x1F7FF), (0x1FA8B, 0x1FA8D), (0x1FACC, 0x1FACC), (0x1FADD, 0x1FADD),
    (0x1FAEB, 0x1FAEB), (0x1FAF9, 0x1FAFA), (0x2B81E, 0x2B81E), (0x3D000, 0x3FC3F),
];

/// Whether `c` was unassigned in Unicode 17 and is assigned in Unicode 18, so
/// BigQuery treats it as unassigned.
pub(crate) fn assigned_after_unicode_17(c: char) -> bool {
    in_ranges(ASSIGNED_AFTER_UNICODE_17, c)
}

/// Whether `c` lies in one of `ranges`, sorted and disjoint inclusive bounds of scalar values.
pub(crate) fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    ranges
        .binary_search_by(|&(start, end)| {
            if code < start {
                std::cmp::Ordering::Greater
            } else if code > end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::{ASSIGNED_AFTER_UNICODE_17, assigned_after_unicode_17};

    #[test]
    fn the_table_was_derived_for_the_toolchains_unicode_version() {
        assert_eq!(
            char::UNICODE_VERSION,
            (18, 0, 0),
            "ASSIGNED_AFTER_UNICODE_17 holds the scalars UnicodeData.txt 17.0.0 leaves unassigned \
             and 18.0.0 assigns. For another version, re-measure which scalars' char predicates \
             and case mappings differ from Rust 1.99.1 (Unicode 17.0.0): extend the table if \
             they are all unassigned in 17.0.0, else the predicates need their own tables",
        );
        assert!(
            ASSIGNED_AFTER_UNICODE_17
                .windows(2)
                .all(|pair| pair[0].0 <= pair[0].1 && pair[0].1 + 1 < pair[1].0)
        );
    }

    #[test]
    fn a_scalar_is_assigned_after_unicode_17_only_inside_a_range() {
        assert!(assigned_after_unicode_17('\u{558}'));
        assert!(assigned_after_unicode_17('\u{10ED9}'));
        assert!(assigned_after_unicode_17('\u{3FC3F}'));
        assert!(!assigned_after_unicode_17('\u{557}'));
        assert!(!assigned_after_unicode_17('\u{4E2D}'));
        assert!(!assigned_after_unicode_17('\u{3FC40}'));
    }
}
