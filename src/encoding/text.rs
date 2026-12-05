//! `STRING` and `BYTES` functions whose results are pure text: case mapping
//! (at Unicode 17, as BigQuery's), trimming and `TRANSLATE`.

/// Whether BigQuery, following Unicode 17, maps `c` to itself where `char`'s
/// newer data may not: a scalar Unicode 17 left unassigned, or one of four
/// lowercase letters that Unicode 18 paired with new capitals.
fn uncased_in_unicode_17(c: char) -> bool {
    super::unicode_version::assigned_after_unicode_17(c)
        || matches!(c, '\u{277}' | '\u{27C}' | '\u{AB4B}' | '\u{AB4C}')
}

/// A scalar that maps to itself in Unicode 17 and 18 and is cased exactly when
/// `c` is in Unicode 17, which is all `str::to_lowercase` reads of a capital
/// sigma's neighbours.
fn unicode_17_stand_in(c: char) -> char {
    if super::unicode_version::assigned_after_unicode_17(c) {
        '\u{378}'
    } else {
        '\u{138}'
    }
}

/// `UPPER(s)` when `upper`, else `LOWER(s)`: full Unicode case mapping,
/// including a final capital sigma's context-dependent lowercase.
pub fn case_map_str(s: &str, upper: bool) -> String {
    if !s.chars().any(uncased_in_unicode_17) {
        return if upper {
            s.to_uppercase()
        } else {
            s.to_lowercase()
        };
    }
    let mut out = String::with_capacity(s.len());
    if upper {
        // Uppercasing reads no context.
        for c in s.chars() {
            if uncased_in_unicode_17(c) {
                out.push(c);
            } else {
                out.extend(c.to_uppercase());
            }
        }
        return out;
    }
    // Lowercasing a capital sigma reads its neighbours, so lower a copy whose
    // stand-ins carry the Unicode 17 properties, then put each scalar back.
    let stand_ins: String = s
        .chars()
        .map(|c| {
            if uncased_in_unicode_17(c) {
                unicode_17_stand_in(c)
            } else {
                c
            }
        })
        .collect();
    let lowered = stand_ins.to_lowercase();
    let mut lowered = lowered.chars();
    for c in s.chars() {
        if uncased_in_unicode_17(c) {
            lowered.next();
            out.push(c);
        } else {
            // `str::to_lowercase` writes each scalar's own mapping, and a
            // capital sigma's single scalar either way.
            out.extend(lowered.by_ref().take(c.to_lowercase().count()));
        }
    }
    out
}

/// `INITCAP`'s mapping for a capitalized scalar: its full uppercase when that
/// is one scalar, else the single scalar BigQuery uses.
pub fn simple_uppercase(c: char) -> char {
    if uncased_in_unicode_17(c) {
        return c;
    }
    let mut mapped = c.to_uppercase();
    let first = mapped.next().expect("a case mapping is never empty");
    if mapped.next().is_none() {
        return first;
    }
    match c as u32 {
        cp @ (0x1F80..=0x1F87 | 0x1F90..=0x1F97 | 0x1FA0..=0x1FA7) => {
            char::from_u32(cp + 8).expect("the runs stay inside the Greek Extended block")
        }
        0x1FB3 => '\u{1FBC}',
        0x1FC3 => '\u{1FCC}',
        0x1FF3 => '\u{1FFC}',
        _ => c,
    }
}

/// `INITCAP`'s mapping for the other scalars: the full lowercase when that is
/// one scalar, `i` for `İ`, else `c` itself.
pub fn simple_lowercase(c: char) -> char {
    if uncased_in_unicode_17(c) {
        return c;
    }
    let mut mapped = c.to_lowercase();
    let first = mapped.next().expect("a case mapping is never empty");
    if mapped.next().is_none() {
        return first;
    }
    match c {
        '\u{0130}' => 'i',
        _ => c,
    }
}

/// `UPPER(bytes)` when `upper`, else `LOWER(bytes)`: only ASCII letters
/// change.
pub fn case_map_bytes(bytes: &[u8], upper: bool) -> Vec<u8> {
    if upper {
        bytes.to_ascii_uppercase()
    } else {
        bytes.to_ascii_lowercase()
    }
}

/// A membership table of `bytes`, for [`trim_bytes`].
pub fn byte_set(bytes: &[u8]) -> [bool; 256] {
    let mut in_set = [false; 256];
    for &byte in bytes {
        in_set[usize::from(byte)] = true;
    }
    in_set
}

/// `b` without its leading (when `left`) and trailing (when `right`) bytes in
/// `in_set`, as `TRIM`, `LTRIM` and `RTRIM` on `BYTES` do.
pub fn trim_bytes<'a>(b: &'a [u8], in_set: &[bool; 256], left: bool, right: bool) -> &'a [u8] {
    let mut lo = 0;
    let mut hi = b.len();
    if left {
        while lo < hi && in_set[b[lo] as usize] {
            lo += 1;
        }
    }
    if right {
        while hi > lo && in_set[b[hi - 1] as usize] {
            hi -= 1;
        }
    }
    &b[lo..hi]
}

/// `s` without its leading (when `left`) and trailing (when `right`)
/// characters in `set`, or Unicode whitespace when `set` is `None`, as
/// `TRIM`, `LTRIM` and `RTRIM` do.
pub fn trim_str<'a>(s: &'a str, set: Option<&str>, left: bool, right: bool) -> &'a str {
    let in_set = |c: char| match set {
        Some(set) => set.contains(c),
        None => c.is_whitespace(),
    };
    let mut out = s;
    if left {
        out = out.trim_start_matches(in_set);
    }
    if right {
        out = out.trim_end_matches(in_set);
    }
    out
}

/// A `STRING` `TRANSLATE` mapping: each source character's replacement, or
/// `None` to delete it; other characters are kept.
pub type CharTable = std::collections::HashMap<char, Option<char>>;

/// A `BYTES` `TRANSLATE` mapping, indexed by byte: its replacement, or `None`
/// to delete it.
pub type ByteTable = [Option<u8>; 256];

const TRANSLATE_MAX_OUTPUT_BYTES: usize = 1 << 20;

const TRANSLATE_TOO_LONG: &str = "Output of TRANSLATE exceeds max allowed output size of 1MB";

/// The [`CharTable`] of `TRANSLATE(..., source, target)`: the `i`th source
/// character maps to the `i`th target character, or is deleted when `target`
/// is shorter.
///
/// # Errors
///
/// BigQuery's message when `source` repeats a character.
pub fn char_table(source: &str, target: &str) -> Result<CharTable, String> {
    let mut map = CharTable::new();
    let mut targets = target.chars();
    for c in source.chars() {
        let t = targets.next();
        if map.insert(c, t).is_some() {
            return Err(format!(
                "Duplicate character {} in TRANSLATE source characters",
                super::literal::to_string_literal(&c.to_string())
            ));
        }
    }
    Ok(map)
}

/// Replaces `out` with `s` translated through `table`.
///
/// # Errors
///
/// BigQuery's message when the result exceeds 1 MiB.
pub fn translate_str(out: &mut String, table: &CharTable, s: &str) -> Result<(), &'static str> {
    out.clear();
    for c in s.chars() {
        let Some(t) = table.get(&c).copied().unwrap_or(Some(c)) else {
            continue;
        };
        if out.len() + t.len_utf8() > TRANSLATE_MAX_OUTPUT_BYTES {
            return Err(TRANSLATE_TOO_LONG);
        }
        out.push(t);
    }
    Ok(())
}

/// The [`ByteTable`] of `TRANSLATE(..., source, target)` on `BYTES`, built
/// as [`char_table`] builds its table.
///
/// # Errors
///
/// BigQuery's message when `source` repeats a byte.
pub fn byte_table(source: &[u8], target: &[u8]) -> Result<ByteTable, String> {
    let mut map: ByteTable = std::array::from_fn(|i| Some(i as u8));
    let mut assigned = [false; 256];
    for (i, &sb) in source.iter().enumerate() {
        if assigned[sb as usize] {
            return Err(format!(
                "Duplicate byte 0x{sb:02x} in TRANSLATE source bytes"
            ));
        }
        assigned[sb as usize] = true;
        map[sb as usize] = target.get(i).copied();
    }
    Ok(map)
}

/// Replaces `out` with `s` translated through `table`.
///
/// # Errors
///
/// BigQuery's message when the result exceeds 1 MiB.
pub fn translate_bytes(out: &mut Vec<u8>, table: &ByteTable, s: &[u8]) -> Result<(), &'static str> {
    out.clear();
    for &b in s {
        let Some(m) = table[b as usize] else { continue };
        if out.len() >= TRANSLATE_MAX_OUTPUT_BYTES {
            return Err(TRANSLATE_TOO_LONG);
        }
        out.push(m);
    }
    Ok(())
}

#[cfg(test)]
mod case_mapping_tests {
    use super::{case_map_str, simple_lowercase, simple_uppercase, uncased_in_unicode_17};

    const SURVEYED_SIMPLE_UPPERCASE: [(char, char); 27] = [
        ('\u{1F80}', '\u{1F88}'),
        ('\u{1F81}', '\u{1F89}'),
        ('\u{1F82}', '\u{1F8A}'),
        ('\u{1F83}', '\u{1F8B}'),
        ('\u{1F84}', '\u{1F8C}'),
        ('\u{1F85}', '\u{1F8D}'),
        ('\u{1F86}', '\u{1F8E}'),
        ('\u{1F87}', '\u{1F8F}'),
        ('\u{1F90}', '\u{1F98}'),
        ('\u{1F91}', '\u{1F99}'),
        ('\u{1F92}', '\u{1F9A}'),
        ('\u{1F93}', '\u{1F9B}'),
        ('\u{1F94}', '\u{1F9C}'),
        ('\u{1F95}', '\u{1F9D}'),
        ('\u{1F96}', '\u{1F9E}'),
        ('\u{1F97}', '\u{1F9F}'),
        ('\u{1FA0}', '\u{1FA8}'),
        ('\u{1FA1}', '\u{1FA9}'),
        ('\u{1FA2}', '\u{1FAA}'),
        ('\u{1FA3}', '\u{1FAB}'),
        ('\u{1FA4}', '\u{1FAC}'),
        ('\u{1FA5}', '\u{1FAD}'),
        ('\u{1FA6}', '\u{1FAE}'),
        ('\u{1FA7}', '\u{1FAF}'),
        ('\u{1FB3}', '\u{1FBC}'),
        ('\u{1FC3}', '\u{1FCC}'),
        ('\u{1FF3}', '\u{1FFC}'),
    ];

    #[test]
    fn a_scalar_uncased_in_unicode_17_maps_to_itself() {
        for c in [
            '\u{277}',
            '\u{27C}',
            '\u{AB4B}',
            '\u{AB4C}',
            '\u{A7DD}',
            '\u{1DF41}',
            '\u{1DF95}',
        ] {
            assert!(uncased_in_unicode_17(c), "U+{:04X}", c as u32);
            let text = c.to_string();
            assert_eq!(case_map_str(&text, true), text, "U+{:04X}", c as u32);
            assert_eq!(case_map_str(&text, false), text, "U+{:04X}", c as u32);
            assert_eq!(simple_uppercase(c), c, "U+{:04X}", c as u32);
            assert_eq!(simple_lowercase(c), c, "U+{:04X}", c as u32);
        }
        assert_eq!(
            case_map_str("\u{1DF41}ab\u{1DF95}", true),
            "\u{1DF41}AB\u{1DF95}"
        );
        assert_eq!(case_map_str("AB\u{A7DD}İ", false), "ab\u{A7DD}i\u{307}");
    }

    #[test]
    fn every_character_with_a_longer_full_mapping_was_surveyed() {
        let mut longer_upper = Vec::new();
        let mut longer_lower = Vec::new();
        for cp in 0..=u32::from(char::MAX) {
            let Some(c) = char::from_u32(cp).filter(|&c| !uncased_in_unicode_17(c)) else {
                continue;
            };
            if c.to_uppercase().nth(1).is_some() {
                longer_upper.push(c);
            }
            if c.to_lowercase().nth(1).is_some() {
                longer_lower.push(c);
            }
        }
        assert_eq!(longer_upper.len(), 102);
        assert_eq!(longer_lower, ['\u{0130}']);
        assert_eq!(simple_lowercase('\u{0130}'), 'i');
        for c in longer_upper {
            let surveyed = SURVEYED_SIMPLE_UPPERCASE
                .iter()
                .find(|(from, _)| *from == c)
                .map_or(c, |(_, to)| *to);
            assert_eq!(simple_uppercase(c), surveyed, "U+{:04X}", c as u32);
        }
    }
}
