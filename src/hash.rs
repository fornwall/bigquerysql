//! The crate's hash tables. They find their entries through one [`HashIndex`], where the
//! standard library's would compile about 3 KB for each type of entry.

use std::borrow::Borrow;
use std::hash::{Hash, Hasher};

/// A map that yields its entries in the order of insertion.
#[derive(Debug, Clone)]
pub(crate) struct HashMap<K, V> {
    entries: Vec<(K, V)>,
    index: HashIndex,
}

impl<K, V> Default for HashMap<K, V> {
    fn default() -> Self {
        HashMap {
            entries: Vec::new(),
            index: HashIndex::default(),
        }
    }
}

impl<K: Hash + Eq, V> HashMap<K, V> {
    fn position<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
    {
        if self.entries.is_empty() {
            return None;
        }
        self.index
            .find(self.entries.len(), &|| hash_of(key), &mut |at| {
                self.entries[at].0.borrow() == key
            })
    }

    /// Adds `key`, which the map has not.
    fn push(&mut self, key: K, value: V) {
        self.entries.push((key, value));
        self.index
            .cover(self.entries.len(), &|at| hash_of(&self.entries[at].0));
    }

    pub(crate) fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let at = self.position(key)?;
        Some(&self.entries[at].1)
    }

    pub(crate) fn get_mut<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let at = self.position(key)?;
        Some(&mut self.entries[at].1)
    }

    pub(crate) fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.get(key).is_some()
    }

    /// Sets the value of `key` and returns the one it replaces.
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(at) = self.position(&key) {
            return Some(std::mem::replace(&mut self.entries[at].1, value));
        }
        self.push(key, value);
        None
    }

    /// The value of `key`, which `value` gives if the map has none.
    pub(crate) fn get_or_insert_with(&mut self, key: K, value: impl FnOnce() -> V) -> &mut V {
        let at = self.position(&key).unwrap_or_else(|| {
            self.push(key, value());
            self.entries.len() - 1
        });
        &mut self.entries[at].1
    }
}

impl<K, V> HashMap<K, V> {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &(K, V)> {
        self.entries.iter()
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, value)| value)
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.entries.iter_mut().map(|(_, value)| value)
    }
}

impl<K, V> IntoIterator for HashMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<K: Hash + Eq, V> Extend<(K, V)> for HashMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, entries: I) {
        for (key, value) in entries {
            self.insert(key, value);
        }
    }
}

impl<K: Hash + Eq, V> FromIterator<(K, V)> for HashMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut map = HashMap::default();
        map.extend(entries);
        map
    }
}

/// A set of keys.
#[derive(Debug, Clone)]
pub(crate) struct HashSet<K>(HashMap<K, ()>);

impl<K> Default for HashSet<K> {
    fn default() -> Self {
        HashSet(HashMap::default())
    }
}

impl<K: Hash + Eq> HashSet<K> {
    /// Adds `key` and returns whether the set did not have it.
    pub(crate) fn insert(&mut self, key: K) -> bool {
        self.0.insert(key, ()).is_none()
    }

    pub(crate) fn contains<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.0.contains_key(key)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl<K: Hash + Eq> Extend<K> for HashSet<K> {
    fn extend<I: IntoIterator<Item = K>>(&mut self, keys: I) {
        self.0.extend(keys.into_iter().map(|key| (key, ())));
    }
}

/// The entries of a map up to which looking at each key is faster than hashing.
const SCANNED: usize = 8;

/// Positions in a list, by the hash of what stands there. Lookups yield them in insertion
/// order, and callers compare the entries, since different ones can share a hash.
#[derive(Debug, Clone, Default)]
pub(crate) struct HashIndex {
    /// The low half of each hash and the number after its position, in the first slot that was free
    /// from the hash on. A free slot holds zeros, and at least half of the slots are free.
    slots: Vec<(u32, u32)>,
    len: usize,
}

impl HashIndex {
    pub(crate) fn insert(&mut self, hash: u64, position: usize) {
        self.len += 1;
        if self.slots.len() < 2 * self.len {
            self.grow();
        }
        self.place(hash as u32, position as u32 + 1);
    }

    fn grow(&mut self) {
        let slots = vec![(0, 0); (2 * self.slots.len()).max(8)];
        let old = std::mem::replace(&mut self.slots, slots);
        // From a free slot on, those of one hash are in insertion order.
        let free = old.iter().position(|slot| slot.1 == 0).unwrap_or(0);
        for &(hash, next) in old[free..].iter().chain(&old[..free]) {
            if next != 0 {
                self.place(hash, next);
            }
        }
    }

    fn place(&mut self, hash: u32, next: u32) {
        let last = self.slots.len() - 1;
        let mut at = hash as usize & last;
        while self.slots[at].1 != 0 {
            at = (at + 1) & last;
        }
        self.slots[at] = (hash, next);
    }

    pub(crate) fn positions(&self, hash: u64) -> impl Iterator<Item = usize> {
        let hash = hash as u32;
        let mut at = hash as usize;
        std::iter::from_fn(move || {
            loop {
                let (found, next) = *self.slots.get(at & self.slots.len().wrapping_sub(1))?;
                at += 1;
                if next == 0 {
                    return None;
                }
                if found == hash {
                    return Some(next as usize - 1);
                }
            }
        })
    }

    /// Indexes the entries of a list of `len` that are not indexed yet, if it is not one to scan.
    fn cover(&mut self, len: usize, hash: &dyn Fn(usize) -> u64) {
        if len > SCANNED {
            for at in self.len..len {
                self.insert(hash(at), at);
            }
        }
    }

    /// The first position in a list of `len` whose entry `is_sought` and has the hash that `hash`
    /// gives.
    fn find(
        &self,
        len: usize,
        hash: &dyn Fn() -> u64,
        is_sought: &mut dyn FnMut(usize) -> bool,
    ) -> Option<usize> {
        if len <= SCANNED {
            return (0..len).find(|&at| is_sought(at));
        }
        self.positions(hash()).find(|&at| is_sought(at))
    }
}

pub(crate) fn hash_of(key: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = FastHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

/// Hashes small keys, such as column ids, spans and names, without the standard library's
/// protection against chosen keys, which costs more than the lookup itself.
#[derive(Default)]
pub(crate) struct FastHasher(u64);

impl Hasher for FastHasher {
    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write_usize(&mut self, word: usize) {
        self.write_u64(word as u64);
    }

    fn write(&mut self, bytes: &[u8]) {
        words(bytes).for_each(|word| self.write_u64(word));
    }

    /// The product's high bits depend on every input bit, and hash tables read the low ones.
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

/// `bytes` as little-endian words, the last one padded with zeros.
pub(crate) fn words(bytes: &[u8]) -> impl Iterator<Item = u64> {
    let (words, rest) = bytes.as_chunks();
    let last = rest
        .iter()
        .rev()
        .fold(0, |word, &byte| (word << 8) | u64::from(byte));
    words
        .iter()
        .map(|&word| u64::from_le_bytes(word))
        .chain((!rest.is_empty()).then_some(last))
}

#[cfg(test)]
mod tests {
    use super::{HashIndex, HashMap, SCANNED};

    #[test]
    fn positions_sharing_a_hash_are_found_in_insertion_order() {
        let mut index = HashIndex::default();
        // The hashes start at the last slot, so that some positions wrap to the first ones.
        for position in 0..100 {
            index.insert([7, 15, u64::MAX][position % 3], position);
            for (hash, first) in [(7, 0), (15, 1), (u64::MAX, 2)] {
                let expected: Vec<_> = (first..=position).step_by(3).collect();
                assert_eq!(index.positions(hash).collect::<Vec<_>>(), expected);
            }
        }
        assert_eq!(index.positions(8).next(), None);
        assert_eq!(HashIndex::default().positions(7).next(), None);
    }

    #[test]
    fn a_map_keeps_the_last_value_of_a_key_in_its_first_place() {
        let mut map = HashMap::default();
        for key in 0..2 * SCANNED {
            assert_eq!(map.get(&key), None);
            assert_eq!(*map.get_or_insert_with(key, || key), key);
            assert_eq!(map.insert(0, key), Some(key.saturating_sub(1)));
            assert_eq!(*map.get_or_insert_with(0, || 0), key);
        }
        let last = 2 * SCANNED - 1;
        assert!(
            map.into_iter().eq([(0, last)]
                .into_iter()
                .chain((1..=last).map(|key| (key, key))))
        );
    }
}
