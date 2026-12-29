//! The crate's hash tables, which all hash with [`FastHasher`].

use std::collections;
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type HashMap<K, V> = collections::HashMap<K, V, BuildHasherDefault<FastHasher>>;
pub(crate) type HashSet<K> = collections::HashSet<K, BuildHasherDefault<FastHasher>>;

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
