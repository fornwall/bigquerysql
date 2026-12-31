use crate::hash::{HashSet, words};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// Comparison and conversion of names without ASCII case, each compiled once.
///
/// The methods of `str` inline their loops wherever they are called, and LLVM unrolls searches of
/// constant name lists into one loop per name. Hundreds of places do this to names and keywords.
pub(crate) trait AsciiCase {
    /// Whether `self` and `other` are equal when ASCII letters are compared without case.
    fn eq_ignore_case(&self, other: &str) -> bool;
    /// A copy of `self` with ASCII letters lowercased.
    fn to_lower(&self) -> String;
    /// A copy of `self` with ASCII letters uppercased.
    fn to_upper(&self) -> String;
}

impl AsciiCase for str {
    #[inline(never)]
    fn eq_ignore_case(&self, other: &str) -> bool {
        self.eq_ignore_ascii_case(other)
    }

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
pub(crate) struct NameSet<'a>(HashSet<CaseInsensitiveName<'a>>);

impl<'a> NameSet<'a> {
    pub(crate) fn insert(&mut self, name: &'a str) -> bool {
        self.0.insert(CaseInsensitiveName(name))
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.0.contains(&CaseInsensitiveName(name))
    }
}

/// The first of `names` that repeats an earlier one, in any case.
pub(crate) fn repeated_name<'a, N: AsRef<str> + ?Sized + 'a>(
    names: impl IntoIterator<Item = &'a N>,
) -> Option<&'a N> {
    let mut seen = NameSet::default();
    names.into_iter().find(|&name| !seen.insert(name.as_ref()))
}

/// Each of `names` that repeats an earlier one, once.
pub(crate) fn repeated_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let (mut seen, mut repeated) = (NameSet::default(), NameSet::default());
    let names = names.into_iter();
    names
        .filter(|&name| !seen.insert(name) && repeated.insert(name))
        .collect()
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
    use super::{CaseInsensitiveName, NameSet, is_space_char};

    #[test]
    fn names_order_and_hash_by_their_ascii_folded_bytes() {
        let mut names = NameSet::default();
        for (name, is_new) in [("Key_ÅA", true), ("kEY_Åa", false), ("key_åa", true)] {
            assert_eq!(names.insert(name), is_new, "{name}");
        }
        let long = "Q".repeat(71);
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
