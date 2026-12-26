use crate::hash::{FastSet, words};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

const INLINE: usize = 64;

pub(crate) enum Lowered {
    Inline { buf: [u8; INLINE], len: usize },
    Spilled(String),
}

// Out of line: inlined, its copy, lower-casing loop and spill path took about 900 bytes at each
// of its callers, all of them name lookups that cost far more than the call.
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
/// compared this way in hundreds of places, so calling one shared copy keeps them small.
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
/// conversion loop wherever they are called, which is in about seventy places that normalize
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
        // Setting every byte's case bit folds letters, and merges a few other bytes that
        // comparing the names tells apart.
        words(self.0.as_bytes()).for_each(|word| state.write_u64(word | 0x2020_2020_2020_2020));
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
pub(crate) struct NameSet<'a>(FastSet<CaseInsensitiveName<'a>>);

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

/// Whether `name` has the spelling of an unquoted identifier, including keywords.
pub(crate) fn has_identifier_spelling(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(is_identifier_start) && bytes.all(is_identifier_byte)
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
    use super::{CaseInsensitiveName, INLINE, NameSet, is_space_char, lower};

    #[test]
    fn a_name_of_any_length_is_lowercased() {
        for name in [
            "",
            "$Count_ÅÉ",
            &"A".repeat(INLINE),
            &"A".repeat(INLINE + 1),
        ] {
            assert_eq!(lower(name).as_str(), name.to_ascii_lowercase());
        }
    }

    #[test]
    fn names_order_and_hash_by_their_ascii_folded_bytes() {
        let mut names = NameSet::default();
        for (name, is_new) in [("Key_ÅA", true), ("kEY_Åa", false), ("key_åa", true)] {
            assert_eq!(names.insert(name), is_new, "{name}");
        }
        let long = "Q".repeat(INLINE + 7);
        assert!(names.insert(&long));
        assert!(names.contains(&long.to_ascii_lowercase()));
        assert!(CaseInsensitiveName("a_") < CaseInsensitiveName("B"));
        assert!(CaseInsensitiveName("key") < CaseInsensitiveName("KEYS"));
    }

    #[test]
    fn space_includes_the_vertical_tab() {
        let spaces: String = ('\0'..='\u{3000}').filter(|&c| is_space_char(c)).collect();
        assert_eq!(spaces, "\t\n\x0b\x0c\r ");
    }
}
