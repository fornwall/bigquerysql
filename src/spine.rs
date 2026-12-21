//! Links of the chains a statement can repeat without bound, such as `a + b + c`.
//!
//! A node's derived `Clone`, `PartialEq`, `Hash` and `Debug` recurse into its link, which would
//! overflow the stack on a long chain. A [`Spine`] instead visits the chain's nodes in a loop,
//! running each node's derived implementation with the node's own link skipped.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::iter;
use std::ops::{Deref, DerefMut};
use std::ptr;

/// A node that can continue a chain through a [`Spine`].
#[expect(unnameable_types, reason = "only the nodes of the trees implement it")]
pub trait SpineNode: Sized {
    /// The next node along the chain; `None` for the node that ends it.
    fn spine_child(&self) -> Option<&Self>;

    /// Moves that node out for its chain to be dropped in a loop, leaving a node without children;
    /// `None` also for a node that drops its chain itself.
    fn take_spine_child(&mut self) -> Option<Self> {
        None
    }
}

thread_local! {
    /// The node whose link the innermost loop skips, because the loop visits that node itself.
    static SKIPPED: Cell<*const ()> = const { Cell::new(ptr::null()) };
    /// What cloning the skipped link yields: the rest of the chain, already cloned.
    static CLONED: Cell<Option<Box<dyn Any>>> = const { Cell::new(None) };
}

/// Runs `visit` on a node with its link to `child` skipped.
fn skipping<T, R>(child: &T, visit: impl FnOnce() -> R) -> R {
    struct Restore(*const ());
    impl Drop for Restore {
        fn drop(&mut self) {
            SKIPPED.set(self.0);
        }
    }
    let _restore = Restore(SKIPPED.replace(ptr::from_ref(child).cast()));
    visit()
}

/// A boxed child on a chain of nested nodes, such as the left operand of a long `a + b + c ...`.
///
/// It dereferences to the node. Its `Clone`, `PartialEq`, `Hash`, `Debug` and `Drop` walk the
/// chain iteratively, so they do not overflow the stack however long the chain grows.
pub struct Spine<T: SpineNode>(Box<T>);

impl<T: SpineNode> Spine<T> {
    /// Boxes `node` as a chain link.
    pub fn new(node: T) -> Self {
        Spine(Box::new(node))
    }

    fn is_skipped(&self) -> bool {
        ptr::from_ref(&*self.0).cast() == SKIPPED.get()
    }
}

impl<T: SpineNode> Drop for Spine<T> {
    fn drop(&mut self) {
        let mut next = self.take_spine_child();
        while let Some(mut node) = next {
            next = node.take_spine_child();
        }
    }
}

impl<T: SpineNode> Deref for Spine<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: SpineNode> DerefMut for Spine<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: SpineNode + Clone + 'static> Clone for Spine<T> {
    fn clone(&self) -> Self {
        if self.is_skipped() {
            let cloned = CLONED.take().and_then(|cloned| cloned.downcast().ok());
            return Spine(cloned.expect("the loop clones a link before the node that holds it"));
        }
        let chain: Vec<&T> = iter::successors(Some(&**self), |node| node.spine_child()).collect();
        let mut links = chain.iter().rev();
        let mut child = *links.next().expect("a chain has a last node");
        let mut cloned = Box::new(child.clone());
        for node in links {
            let outer = CLONED.replace(Some(cloned));
            cloned = Box::new(skipping(child, || (*node).clone()));
            CLONED.set(outer);
            child = node;
        }
        Spine(cloned)
    }
}

impl<T: SpineNode + PartialEq> PartialEq for Spine<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.is_skipped() {
            return true;
        }
        let (mut a, mut b): (&T, &T) = (self, other);
        loop {
            match (a.spine_child(), b.spine_child()) {
                (Some(next_a), Some(next_b)) => {
                    if !skipping(next_a, || a == b) {
                        return false;
                    }
                    (a, b) = (next_a, next_b);
                }
                (None, None) => return a == b,
                _ => return false,
            }
        }
    }
}

impl<T: SpineNode + Eq> Eq for Spine<T> {}

impl<T: SpineNode + Hash> Hash for Spine<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if self.is_skipped() {
            return;
        }
        let mut node: &T = self;
        while let Some(child) = node.spine_child() {
            skipping(child, || node.hash(state));
            node = child;
        }
        node.hash(state);
    }
}

/// Renders a chain of several nodes as a flat list, the outermost first, with `..` for each link.
impl<T: SpineNode + fmt::Debug> fmt::Debug for Spine<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_skipped() {
            return f.write_str("..");
        }
        let mut node: &T = self;
        if node.spine_child().is_none() {
            return node.fmt(f);
        }
        let mut list = f.debug_list();
        while let Some(child) = node.spine_child() {
            skipping(child, || {
                list.entry(node);
            });
            node = child;
        }
        list.entry(node).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::DefaultHasher;

    #[derive(Debug, Clone, PartialEq, Hash)]
    struct Node {
        before: Option<Spine<Node>>,
        link: Option<Spine<Node>>,
        after: Option<Spine<Node>>,
        value: usize,
    }

    impl SpineNode for Node {
        fn spine_child(&self) -> Option<&Node> {
            self.link.as_deref()
        }
    }

    /// A chain of `values`, each node of which holds the chains `before` and `after`.
    fn chain(values: &[usize], before: Option<&Node>, after: Option<&Node>) -> Node {
        let side = |node: Option<&Node>| node.cloned().map(Spine::new);
        let node = |link, value| Node {
            before: side(before),
            link,
            after: side(after),
            value,
        };
        let (last, rest) = values.split_last().expect("a chain has a node");
        rest.iter().rev().fold(node(None, *last), |child, &value| {
            node(Some(Spine::new(child)), value)
        })
    }

    fn hash(node: &Node) -> u64 {
        let mut hasher = DefaultHasher::new();
        node.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn chains_beside_a_link_are_cloned_compared_and_hashed_too() {
        let (a, b) = (chain(&[1, 2, 3], None, None), chain(&[1, 2, 4], None, None));
        let nested = |before, after| chain(&[5, 6, 7], Some(before), Some(after));
        let node = nested(&a, &b);
        assert_eq!(node.clone(), node);
        assert_eq!(hash(&node.clone()), hash(&node));
        for other in [
            nested(&b, &b),
            nested(&a, &a),
            chain(&[5, 6], Some(&a), Some(&b)),
        ] {
            assert_ne!(other, node);
            assert_ne!(hash(&other), hash(&node));
        }
    }

    #[test]
    fn debug_renders_a_chain_as_a_flat_list() {
        let node = |link, value| {
            format!("Node {{ before: None, link: {link}, after: None, value: {value} }}")
        };
        let list = format!(
            "Some([{}, {}, {}])",
            node("Some(..)", 2),
            node("Some(..)", 3),
            node("None", 4)
        );
        assert_eq!(
            format!("{:?}", chain(&[1, 2, 3, 4], None, None)),
            node(&list, 1)
        );
        assert_eq!(
            format!("{:?}", chain(&[1, 2], None, None)),
            node(&format!("Some({})", node("None", 2)), 1)
        );
    }
}
