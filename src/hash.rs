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
        // Many maps stay empty.
        if self.entries.is_empty() {
            return None;
        }
        self.position_with_hash(hash_of(key), key)
    }

    fn position_with_hash<Q: Eq + ?Sized>(&self, hash: u64, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
    {
        self.index
            .find(hash, &mut |at| self.entries[at].0.borrow() == key)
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
        let hash = hash_of(&key);
        if let Some(at) = self.position_with_hash(hash, &key) {
            return Some(std::mem::replace(&mut self.entries[at].1, value));
        }
        self.index.insert(hash, self.entries.len());
        self.entries.push((key, value));
        None
    }

    /// The value of `key`, which `value` gives if the map has none.
    pub(crate) fn get_or_insert_with(&mut self, key: K, value: impl FnOnce() -> V) -> &mut V {
        let hash = hash_of(&key);
        let at = self.position_with_hash(hash, &key).unwrap_or_else(|| {
            self.index.insert(hash, self.entries.len());
            self.entries.push((key, value()));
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

/// Positions in a list, by the hash of what stands there. Lookups yield them in insertion
/// order, and callers compare the entries, since different ones can share a hash.
#[derive(Debug, Clone, Default)]
pub(crate) struct HashIndex {
    /// Each hash and position, in the first slot that was free from the hash on. At least half
    /// of the slots are free.
    slots: Vec<Option<(u64, usize)>>,
    len: usize,
}

impl HashIndex {
    pub(crate) fn insert(&mut self, hash: u64, position: usize) {
        self.len += 1;
        if self.slots.len() < 2 * self.len {
            self.grow();
        }
        self.place(hash, position);
    }

    fn grow(&mut self) {
        let slots = vec![None; (2 * self.slots.len()).max(8)];
        let old = std::mem::replace(&mut self.slots, slots);
        // From a free slot on, those of one hash are in insertion order.
        let free = old.iter().position(Option::is_none).unwrap_or(0);
        for (hash, position) in old[free..].iter().chain(&old[..free]).copied().flatten() {
            self.place(hash, position);
        }
    }

    fn place(&mut self, hash: u64, position: usize) {
        let last = self.slots.len() - 1;
        let mut at = hash as usize & last;
        while self.slots[at].is_some() {
            at = (at + 1) & last;
        }
        self.slots[at] = Some((hash, position));
    }

    pub(crate) fn positions(&self, hash: u64) -> impl Iterator<Item = usize> {
        let mut at = hash as usize;
        std::iter::from_fn(move || {
            loop {
                let (found, position) =
                    (*self.slots.get(at & self.slots.len().wrapping_sub(1))?)?;
                at = at.wrapping_add(1);
                if found == hash {
                    return Some(position);
                }
            }
        })
    }

    /// The first position with `hash` whose entry `is_sought`.
    fn find(&self, hash: u64, is_sought: &mut dyn FnMut(usize) -> bool) -> Option<usize> {
        self.positions(hash).find(|&at| is_sought(at))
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
    use super::{HashIndex, HashMap};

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
        assert_eq!(map.insert("b", 1), None);
        assert_eq!(*map.get_or_insert_with("a", || 2), 2);
        assert_eq!(*map.get_or_insert_with("b", || 3), 1);
        assert_eq!(map.insert("b", 4), Some(1));
        assert!(map.values().eq(&[4, 2]));
        assert_eq!((map.get("a"), map.get("c")), (Some(&2), None));
    }
}
