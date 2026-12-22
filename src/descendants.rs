/// A depth-first preorder traversal of a syntax or resolved tree, which includes the starting
/// node.
#[derive(Debug)]
pub struct Descendants<N> {
    stack: Vec<N>,
    pending: Option<N>,
    children: fn(N, &mut Vec<N>),
}

impl<N: Copy> Descendants<N> {
    /// Walks from `root`, where `children` appends a node's direct children in order.
    pub(crate) fn new(root: N, children: fn(N, &mut Vec<N>)) -> Self {
        let mut stack = Vec::with_capacity(16);
        stack.push(root);
        Descendants {
            stack,
            pending: None,
            children,
        }
    }

    /// Skips the children of the most recently yielded node.
    pub fn skip_children(&mut self) {
        self.pending = None;
    }
}

impl<N: Copy> Iterator for Descendants<N> {
    type Item = N;

    fn next(&mut self) -> Option<N> {
        if let Some(node) = self.pending.take() {
            let from = self.stack.len();
            (self.children)(node, &mut self.stack);
            self.stack[from..].reverse();
        }
        self.pending = self.stack.pop();
        self.pending
    }
}
