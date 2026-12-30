//! Finds the entries of a list by name.

use crate::ascii::{AsciiCase as _, CaseInsensitiveName};
use crate::hash::{HashIndex, hash_of};
use std::cell::OnceCell;
use std::ops::Deref;

pub(super) trait Named {
    fn name(&self) -> &str;
}

impl Named for &str {
    fn name(&self) -> &str {
        self
    }
}

/// Shorter lists are scanned, which is faster than hashing into them.
pub(super) const INDEXED_LENGTH: usize = 64;

/// A list whose entries are found by name, compared without ASCII case.
#[derive(Clone, Default)]
pub(super) struct Names<L> {
    list: L,
    /// Of a long list, built by the first lookup, since many lists see none.
    index: OnceCell<HashIndex>,
}

impl<T: Named, L: Deref<Target = [T]>> Names<L> {
    pub(super) fn new(list: L) -> Self {
        Self {
            list,
            index: OnceCell::new(),
        }
    }

    fn index(&self) -> &HashIndex {
        self.index
            .get_or_init(|| index_of(&mut self.list.iter().map(T::name)))
    }

    /// The positions of the entries named `name`, in order.
    pub(super) fn positions(&self, name: &str) -> impl Iterator<Item = usize> {
        let named = move |&at: &usize| {
            let candidate = self.list[at].name();
            // Names of one length mostly differ in their last character.
            candidate.len() == name.len()
                && last_letter(candidate) == last_letter(name)
                && candidate.eq_ignore_case(name)
        };
        let mut scanned = 0..self.list.len();
        let mut hashed =
            (scanned.end >= INDEXED_LENGTH).then(|| self.index().positions(name_hash(name)));
        std::iter::from_fn(move || match &mut hashed {
            None => scanned.find(named),
            Some(hashed) => hashed.find(named),
        })
    }

    /// The position of the first entry named `name`.
    pub(super) fn position(&self, name: &str) -> Option<usize> {
        self.positions(name).next()
    }

    /// The first entry named `name`.
    pub(super) fn first(&self, name: &str) -> Option<&T> {
        self.position(name).map(|at| &self.list[at])
    }

    pub(super) fn into_list(self) -> L {
        self.list
    }
}

impl<T: Named> Names<Vec<T>> {
    pub(super) fn push(&mut self, entry: T) {
        if let Some(index) = self.index.get_mut() {
            index.insert(name_hash(entry.name()), self.list.len());
        }
        self.list.push(entry);
    }
}

impl<T: Named> Extend<T> for Names<Vec<T>> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, entries: I) {
        entries.into_iter().for_each(|entry| self.push(entry));
    }
}

impl<T, L: Deref<Target = [T]>> Deref for Names<L> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.list
    }
}

fn index_of(names: &mut dyn Iterator<Item = &str>) -> HashIndex {
    let mut index = HashIndex::default();
    for (at, name) in names.enumerate() {
        index.insert(name_hash(name), at);
    }
    index
}

/// The last byte of `name`, the same for both cases of a letter.
fn last_letter(name: &str) -> Option<u8> {
    name.as_bytes().last().map(|byte| byte | 0x20)
}

fn name_hash(name: &str) -> u64 {
    hash_of(&CaseInsensitiveName(name))
}

#[cfg(test)]
mod tests {
    use super::{INDEXED_LENGTH, Named, Names};

    impl Named for String {
        fn name(&self) -> &str {
            self
        }
    }

    #[test]
    fn a_growing_list_finds_every_name_whether_scanned_or_indexed() {
        let mut names = Names::new(vec!["Åa".to_string(), "åa".to_string()]);
        for at in 1..INDEXED_LENGTH {
            assert_eq!(names.first(&format!("c{at}")), None);
            names.push(format!("C{at}"));
            names.push("aB".to_string());
            for (name, position) in [(format!("c{at}"), 2 * at), ("ÅA".into(), 0)] {
                assert_eq!(names.positions(&name).collect::<Vec<_>>(), [position]);
            }
            let repeated: Vec<_> = (3..names.len()).step_by(2).collect();
            assert_eq!(names.positions("Ab").collect::<Vec<_>>(), repeated);
        }
    }
}
