use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

const INLINE: usize = 64;

pub(crate) enum Lowered {
    Inline { buf: [u8; INLINE], len: usize },
    Spilled(String),
}

// Out of line: inlined, its copy, lower-casing loop and spill path took about 900 bytes at each
// of its call sites, all of them name lookups that cost far more than the call.
#[inline(never)]
pub(crate) fn lower(name: &str) -> Lowered {
    if name.len() <= INLINE {
        let mut buf = [0u8; INLINE];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        buf[..name.len()].make_ascii_lowercase();
        Lowered::Inline {
            buf,
            len: name.len(),
        }
    } else {
        Lowered::Spilled(name.to_ascii_lowercase())
    }
}

impl Lowered {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Inline { buf, len } => std::str::from_utf8(&buf[..*len])
                .expect("ASCII-lowercasing a `str`'s bytes leaves them valid UTF-8"),
            Self::Spilled(s) => s,
        }
    }
}

/// ASCII case-insensitive equality of names, compiled once.
///
/// `str::eq_ignore_ascii_case` inlines its byte loop wherever it is called, and LLVM
/// unrolls searches of constant name lists into one inlined loop per name. Names are
/// compared this way at hundreds of sites, so calling one shared copy keeps them small.
pub(crate) trait EqIgnoreCase {
    /// Whether `self` and `other` are equal when ASCII letters are compared without case.
    fn eq_ignore_case(&self, other: &str) -> bool;
}

impl EqIgnoreCase for str {
    #[inline(never)]
    fn eq_ignore_case(&self, other: &str) -> bool {
        self.eq_ignore_ascii_case(other)
    }
}

/// ASCII case conversion of names into new strings, compiled once.
///
/// `str::to_ascii_lowercase` and `str::to_ascii_uppercase` inline their allocation, copy and
/// conversion loop wherever they are called, which is at about seventy sites that normalize
/// names and keywords for lookups and messages.
pub(crate) trait AsciiCase {
    /// A copy of `self` with ASCII letters lowercased.
    fn to_lower(&self) -> String;
    /// A copy of `self` with ASCII letters uppercased.
    fn to_upper(&self) -> String;
}

impl AsciiCase for str {
    #[inline(never)]
    fn to_lower(&self) -> String {
        self.to_ascii_lowercase()
    }

    #[inline(never)]
    fn to_upper(&self) -> String {
        self.to_ascii_uppercase()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CaseInsensitiveName<'a>(pub(crate) &'a str);

impl CaseInsensitiveName<'_> {
    fn folded(self) -> impl Iterator<Item = u8> {
        self.0.bytes().map(|byte| byte.to_ascii_lowercase())
    }
}

impl Hash for CaseInsensitiveName<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut folded = [0; INLINE];
        for chunk in self.0.as_bytes().chunks(INLINE) {
            folded[..chunk.len()].copy_from_slice(chunk);
            folded[..chunk.len()].make_ascii_lowercase();
            state.write(&folded[..chunk.len()]);
        }
    }
}

impl PartialEq for CaseInsensitiveName<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_case(other.0)
    }
}

impl Eq for CaseInsensitiveName<'_> {}

impl Ord for CaseInsensitiveName<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.folded().cmp(other.folded())
    }
}

impl PartialOrd for CaseInsensitiveName<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Default)]
pub(crate) struct NameSet<'a>(HashSet<CaseInsensitiveName<'a>>);

impl<'a> NameSet<'a> {
    pub(crate) fn insert(&mut self, name: &'a str) -> bool {
        self.0.insert(CaseInsensitiveName(name))
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.contains(&CaseInsensitiveName(name))
    }
}

/// Whether an unquoted identifier may start with `byte`.
pub(crate) const fn is_identifier_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

/// Whether an unquoted identifier may contain `byte` after its first.
pub(crate) fn is_identifier_byte(byte: u8) -> bool {
    static IDENTIFIER_BYTES: [bool; 256] = {
        let mut allowed = [false; 256];
        let mut byte = 0u8;
        while byte < 0x80 {
            allowed[byte as usize] = is_identifier_start(byte) || byte.is_ascii_digit();
            byte += 1;
        }
        allowed
    };
    IDENTIFIER_BYTES[byte as usize]
}

pub(crate) fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

pub(crate) fn is_space_char(c: char) -> bool {
    u8::try_from(c).is_ok_and(is_space)
}

pub(crate) fn same_names(
    expected: impl IntoIterator<Item = impl AsRef<str>>,
    actual: impl IntoIterator<Item = impl AsRef<str>>,
) -> bool {
    let mut actual = actual.into_iter();
    starts_with_names(&mut actual, expected) && actual.next().is_none()
}

pub(crate) fn starts_with_names(
    names: impl IntoIterator<Item = impl AsRef<str>>,
    prefix: impl IntoIterator<Item = impl AsRef<str>>,
) -> bool {
    let mut names = names.into_iter();
    prefix.into_iter().all(|part| {
        names
            .next()
            .is_some_and(|name| name.as_ref().eq_ignore_case(part.as_ref()))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CaseInsensitiveName, INLINE, NameSet, is_space, is_space_char, lower, same_names,
        starts_with_names,
    };
    use std::collections::HashMap;
    use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher, RandomState};

    #[derive(Default)]
    struct WriteCounter {
        writes: usize,
        bytes: usize,
    }

    impl Hasher for WriteCounter {
        fn finish(&self) -> u64 {
            self.bytes as u64
        }

        fn write(&mut self, bytes: &[u8]) {
            self.writes += 1;
            self.bytes += bytes.len();
        }
    }

    #[derive(Default)]
    struct CollisionHasher;

    impl Hasher for CollisionHasher {
        fn finish(&self) -> u64 {
            0
        }

        fn write(&mut self, _bytes: &[u8]) {}
    }

    #[test]
    fn agrees_with_to_ascii_lowercase() {
        let long = "Z".repeat(INLINE + 7);
        for name in [
            "",
            "abs",
            "ABS",
            "AbS",
            "$count_star",
            "safe_convert_bytes_to_string",
            "ÅNGSTRÖM",
            "日本語",
            "ﬀ",
            &"a".repeat(INLINE),
            &"A".repeat(INLINE + 1),
            &long,
        ] {
            assert_eq!(lower(name).as_str(), name.to_ascii_lowercase(), "{name:?}");
        }
    }

    #[test]
    fn spills_only_past_the_inline_capacity() {
        assert!(matches!(
            lower(&"a".repeat(INLINE)),
            super::Lowered::Inline { .. }
        ));
        assert!(matches!(
            lower(&"a".repeat(INLINE + 1)),
            super::Lowered::Spilled(_)
        ));
    }

    #[test]
    fn case_insensitive_names_order_hash_and_compare_ascii_folded_bytes() {
        let hasher = RandomState::new();
        assert!(CaseInsensitiveName("Key") == CaseInsensitiveName("kEY"));
        assert_eq!(
            hasher.hash_one(CaseInsensitiveName("ÅA")),
            hasher.hash_one(CaseInsensitiveName("Åa"))
        );
        assert!(CaseInsensitiveName("Åa") != CaseInsensitiveName("åa"));
        assert!(CaseInsensitiveName("a_") < CaseInsensitiveName("B"));
        assert!(CaseInsensitiveName("key") < CaseInsensitiveName("KEYS"));
    }

    #[test]
    fn a_case_insensitive_name_hashes_in_bounded_chunks() {
        let mut counter = WriteCounter::default();
        CaseInsensitiveName(&"A".repeat(4096)).hash(&mut counter);
        assert_eq!((counter.writes, counter.bytes), (4096 / INLINE, 4096));
    }

    #[test]
    fn case_insensitive_name_keys_distinguish_hash_collisions() {
        let mut names = HashMap::with_hasher(BuildHasherDefault::<CollisionHasher>::default());

        assert_eq!(names.insert(CaseInsensitiveName("first"), 1), None);
        assert_eq!(names.insert(CaseInsensitiveName("second"), 2), None);
        assert_eq!(names.insert(CaseInsensitiveName("FIRST"), 3), Some(1));
        assert_eq!(names.len(), 2);
        assert_eq!(names.get(&CaseInsensitiveName("First")), Some(&3));
        assert_eq!(names.get(&CaseInsensitiveName("SECOND")), Some(&2));
    }

    #[test]
    fn space_is_the_six_ascii_whitespace_bytes_including_vertical_tab() {
        let spaces: Vec<u8> = (0..=u8::MAX).filter(|&byte| is_space(byte)).collect();
        assert_eq!(spaces, b"\t\n\x0b\x0c\r ");
        assert!(!b'\x0b'.is_ascii_whitespace());
        let chars: Vec<char> = (0..=0x3000)
            .filter_map(char::from_u32)
            .filter(|&c| is_space_char(c))
            .collect();
        assert_eq!(chars, ['\t', '\n', '\x0b', '\x0c', '\r', ' ']);
    }

    #[test]
    fn name_sequences_match_ascii_case_insensitively_element_by_element() {
        assert!(same_names(["catalog", "Graph"], ["CATALOG", "graph"]));
        assert!(!same_names(["catalog", "Graph"], ["catalog"]));
        assert!(!same_names(["catalog"], ["catalog", "Graph"]));
        assert!(!same_names(["catalog.Graph"], ["catalog", "Graph"]));
        assert!(!same_names(["Åa"], ["åa"]));
        assert!(starts_with_names(["a", "B", "c"], ["A", "b"]));
        assert!(starts_with_names(["a"], [""; 0]));
        assert!(!starts_with_names(["a"], ["a", "b"]));
        assert!(!starts_with_names(["a", "b"], ["b"]));
    }

    #[test]
    fn name_set_is_ascii_case_insensitive() {
        let mut names = NameSet::default();
        assert!(!names.contains("Key"));
        assert!(names.insert("Key"));
        assert!(names.contains("KEY"));
        assert!(!names.insert("key"));

        assert!(names.insert("ÅA"));
        assert!(!names.insert("Åa"));
        assert!(names.insert("åa"));
        assert!(names.contains("åA"));

        let long = "Q".repeat(INLINE + 7);
        assert!(names.insert(&long));
        assert!(names.contains(&long.to_ascii_lowercase()));

        let mut names = NameSet::default();
        let written = (0..4096)
            .map(|at| format!("Column_{at}"))
            .collect::<Vec<_>>();
        for name in &written {
            assert!(names.insert(name));
        }
        for at in 0..4096 {
            assert!(names.contains(&format!("COLUMN_{at}")));
        }
        assert!(!names.contains("COLUMN_4096"));
    }
}
