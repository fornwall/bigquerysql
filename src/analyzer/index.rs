//! Finds the entries of a list by hash.

use crate::ascii::{CaseInsensitiveName, EqIgnoreCase as _};
use crate::hash::{FastHasher, FastMap};
use std::hash::{Hash as _, Hasher as _};

/// Positions in a list, by the hash of what stands there. Lookups yield them in insertion
/// order, and callers compare the entries, since different ones can share a hash.
#[derive(Clone, Default)]
pub(super) struct HashIndex {
    /// The first and last link of each hash.
    chains: FastMap<u64, (usize, usize)>,
    /// A position and the next link of the same hash.
    links: Vec<(usize, Option<usize>)>,
}

impl HashIndex {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            chains: FastMap::with_capacity_and_hasher(capacity, Default::default()),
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

/// Shorter lists are scanned, which is faster than hashing into them.
pub(super) const INDEXED_LENGTH: usize = 64;

/// Finds the entries of a list by name, compared without ASCII case.
#[derive(Clone, Default)]
pub(super) struct NameIndex(Option<HashIndex>);

impl NameIndex {
    pub(super) fn new(entries: &[impl Named]) -> Self {
        Self((entries.len() >= INDEXED_LENGTH).then(|| {
            let mut index = HashIndex::with_capacity(entries.len());
            for (at, entry) in entries.iter().enumerate() {
                index.insert(name_hash(entry.name()), at);
            }
            index
        }))
    }

    /// Records the entry just pushed to `entries`.
    pub(super) fn add_last(&mut self, entries: &[impl Named]) {
        let Some(index) = &mut self.0 else {
            *self = Self::new(entries);
            return;
        };
        let at = entries.len() - 1;
        index.insert(name_hash(entries[at].name()), at);
    }

    /// The position of the first entry named `name`, from `start` on.
    pub(super) fn position<T: Named>(
        &self,
        entries: &[T],
        name: &str,
        start: usize,
    ) -> Option<usize> {
        let is_named = |entry: &T| {
            let candidate = entry.name();
            // Names of one length mostly differ in their last character.
            candidate.len() == name.len()
                && last_letter(candidate) == last_letter(name)
                && candidate.eq_ignore_case(name)
        };
        match &self.0 {
            None => Some(start + entries[start..].iter().position(is_named)?),
            Some(index) => index
                .positions(name_hash(name))
                .find(|&at| at >= start && is_named(&entries[at])),
        }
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
    use super::{HashIndex, INDEXED_LENGTH, NameIndex, Named};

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
        let mut names: Vec<String> = vec!["Åa".into(), "åa".into()];
        let mut index = NameIndex::new(&names);
        for at in names.len()..2 * INDEXED_LENGTH {
            assert_eq!(index.position(&names, &format!("c{at}"), 0), None);
            names.push(format!("C{at}"));
            index.add_last(&names);
            for (name, position) in [(format!("c{at}"), at), ("ÅA".into(), 0), ("åA".into(), 1)] {
                assert_eq!(index.position(&names, &name, 0), Some(position));
                assert_eq!(index.position(&names, &name, position + 1), None);
            }
        }
    }
}
