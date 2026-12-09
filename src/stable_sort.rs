//! Stable sorting through one shared copy of the standard library's sort.
//!
//! `slice::sort_by` and `slice::sort_by_key` compile their merge sort anew for each element
//! type and comparison, about 8 KB at each call site, and the unstable sorts about 3 KB.
//! These functions sort the items' positions instead, always with the same comparison type,
//! and then move the items into place, so the sort itself is compiled once. They also stand
//! in for unstable sorts by keys that are unique, whose result is the same.

use std::cmp::Ordering;

// Positions of at most this many items are sorted on the stack.
const STACK_POSITIONS: usize = 64;

/// Sorts `items` stably by `compare`, as `slice::sort_by` does.
pub(crate) fn sort_by<T>(items: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    let len = items.len();
    if len < 2 {
        return;
    }
    let mut stack = [0; STACK_POSITIONS];
    let mut heap = Vec::new();
    let order = if len <= STACK_POSITIONS {
        &mut stack[..len]
    } else {
        heap.resize(len, 0);
        &mut heap[..]
    };
    sort_positions(order, &mut |a, b| compare(&items[a], &items[b]));
    permute(items, order);
}

/// Sorts `items` stably by the key `key` extracts, as `slice::sort_by_key` does.
pub(crate) fn sort_by_key<T, K: Ord>(items: &mut [T], mut key: impl FnMut(&T) -> K) {
    sort_by(items, |a, b| key(a).cmp(&key(b)));
}

// Fills `order` with the positions `0..order.len()`, stably sorted by `compare`.
#[inline(never)]
fn sort_positions(order: &mut [usize], compare: &mut dyn FnMut(usize, usize) -> Ordering) {
    for (position, slot) in order.iter_mut().enumerate() {
        *slot = position;
    }
    order.sort_by(|&a, &b| compare(a, b));
}

// Moves the item at `order[i]` to `i` for every `i`, following each cycle of the permutation
// and marking the positions it has filled.
fn permute<T>(items: &mut [T], order: &mut [usize]) {
    const FILLED: usize = usize::MAX;
    for start in 0..order.len() {
        let mut at = start;
        loop {
            let from = std::mem::replace(&mut order[at], FILLED);
            if from == start || from == FILLED {
                break;
            }
            items.swap(at, from);
            at = from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_as_the_standard_stable_sort_does() {
        // Pairs whose first elements compare equal keep their written order.
        for len in [0, 1, 2, 3, 17, STACK_POSITIONS, STACK_POSITIONS + 1, 500] {
            let items: Vec<(usize, usize)> = (0..len).map(|i| (i * 7919 % 7, i)).collect();
            let mut ours = items.clone();
            sort_by_key(&mut ours, |&(key, _)| key);
            let mut theirs = items.clone();
            theirs.sort_by_key(|&(key, _)| key);
            assert_eq!(ours, theirs, "{len} items");
            let mut ours = items.clone();
            sort_by(&mut ours, |a, b| b.0.cmp(&a.0));
            let mut theirs = items;
            theirs.sort_by_key(|&(key, _)| std::cmp::Reverse(key));
            assert_eq!(ours, theirs, "{len} items, descending");
        }
    }
}
