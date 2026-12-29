//! Finds the entries of a list by hash.

use crate::ascii::{CaseInsensitiveName, EqIgnoreCase as _};
use crate::hash::{FastHasher, HashMap};
use std::cell::OnceCell;
use std::hash::{Hash as _, Hasher as _};
use std::ops::Deref;

/// Positions in a list, by the hash of what stands there. Lookups yield them in insertion
/// order, and callers compare the entries, since different ones can share a hash.
#[derive(Clone, Default)]
pub(super) struct HashIndex {
    /// The first and last link of each hash.
    chains: HashMap<u64, (usize, usize)>,
    /// A position and the next link of the same hash.
    links: Vec<(usize, Option<usize>)>,
}

impl HashIndex {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            chains: HashMap::with_capacity_and_hasher(capacity, Default::default()),
            links: Vec::with_capacity(capacity),
        }
    }

    pub(super) fn insert(&mut self, hash: u64, position: usize) {
        let link = self.links.len();
        self.links.push((position, None));
        self.chains
            .entry(hash)
            .and_modify(|(_, last)| {
                self.links[*last].1 = Some(link);
                *last = link;
            })
            .or_insert((link, link));
    }

    pub(super) fn positions(&self, hash: u64) -> impl Iterator<Item = usize> {
        let first = self.chains.get(&hash).map(|&(first, _)| first);
        std::iter::successors(first, |&link| self.links[link].1).map(|link| self.links[link].0)
    }
}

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
        self.index.get_or_init(|| {
            let mut index = HashIndex::with_capacity(self.list.len());
            for (at, entry) in self.list.iter().enumerate() {
                index.insert(name_hash(entry.name()), at);
            }
            index
        })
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

fn last_letter(name: &str) -> Option<u8> {
    name.as_bytes().last().map(u8::to_ascii_lowercase)
}

fn name_hash(name: &str) -> u64 {
    let mut hasher = FastHasher::default();
    CaseInsensitiveName(name).hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::{HashIndex, INDEXED_LENGTH, Named, Names};

    impl Named for String {
        fn name(&self) -> &str {
            self
        }
    }

    #[test]
    fn positions_sharing_a_hash_are_found_in_insertion_order() {
        let mut index = HashIndex::default();
        for (hash, position) in [(7, 3), (8, 4), (7, 0), (7, 9)] {
            index.insert(hash, position);
        }
        assert_eq!(index.positions(7).collect::<Vec<_>>(), [3, 0, 9]);
        assert_eq!(index.positions(8).collect::<Vec<_>>(), [4]);
        assert_eq!(index.positions(9).next(), None);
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
