/// Generates the parse tree's generic `Node` enum and the children, span and rendering of the
/// node types from a table of their fields.
macro_rules! visit_nodes {
    (
        nodes { $( $ty:ident $body:tt ),* $(,)? }
        declared { $( $dec:ident ),* $(,)? }
        flattened { $( $flat:ident $flat_body:tt ),* $(,)? }
    ) => {
        visit_nodes!(@enum $($ty,)* $($dec,)*);

        pub(crate) trait Children<'a> {
            fn push_children(self, out: &mut Vec<Node<'a>>);
        }

        pub(crate) trait NodeSpan {
            /// The node's byte range, with the parentheses around an expression.
            fn node_span(&self) -> Span;
        }

        $(
            visit_nodes!(@children $ty $body);
            visit_nodes!(@span_impl $ty $body);

            impl Visitable for $ty {
                fn as_node(&self) -> Node<'_> {
                    Node::$ty(self)
                }
            }
        )*
        $( visit_nodes!(@children $flat $flat_body); )*
    };

    (@enum $($ty:ident),* $(,)?) => {
        /// A borrowed parse tree node of any type, for generic traversal.
        #[derive(Debug, Clone, Copy)]
        pub enum Node<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a $ty),
            )*
        }

        impl<'a> Node<'a> {
            /// Appends this node's direct children to `out`, in field order.
            pub fn children(self, out: &mut Vec<Node<'a>>) {
                match self {
                    $( Node::$ty(node) => Children::push_children(node, out), )*
                }
            }

            /// The node's type name, such as `"Expr"`.
            pub fn kind(self) -> &'static str {
                match self {
                    $( Node::$ty(_) => stringify!($ty), )*
                }
            }

            /// The borrowed node's address, which identifies it within its tree.
            pub fn address(self) -> *const () {
                match self {
                    $( Node::$ty(node) => std::ptr::from_ref(node).cast(), )*
                }
            }

            /// The node's byte range in the original SQL.
            pub fn span(self) -> Span {
                match self {
                    $( Node::$ty(node) => node.node_span(), )*
                }
            }
        }

        impl super::dump::Dump for Node<'_> {
            fn dump(&self, d: &mut super::dump::Dumper) {
                match *self {
                    $( Node::$ty(node) => node.dump(d), )*
                }
            }
        }
    };

    (@children $ty:ident {
        [ $( $wrap:ident($wrap_slot:tt) ),* $(,)? ]
        $( $var:ident { $( $field:ident : $slot:tt ),* $(,)? } ),* $(,)?
    }) => {
        impl<'a> Children<'a> for &'a $ty {
            fn push_children(self, out: &mut Vec<Node<'a>>) {
                match self {
                    $( $ty::$wrap(node) => visit_nodes!(@child out, node, $wrap_slot), )*
                    $( $ty::$var { $($field),* } => {
                        $( visit_nodes!(@child out, $field, $slot); )*
                    } )*
                }
            }
        }
    };
    (@children $ty:ident { $( $field:ident : $slot:tt ),* $(,)? }) => {
        impl<'a> Children<'a> for &'a $ty {
            #[allow(
                unused_variables,
                reason = "a node type whose slots are all `_` never touches `out`, and \
                          `expect` would go unfulfilled on every expansion that does"
            )]
            fn push_children(self, out: &mut Vec<Node<'a>>) {
                let $ty { $($field),* } = self;
                $( visit_nodes!(@child out, $field, $slot); )*
            }
        }
    };

    (@child $out:ident, $field:tt, _) => {
        { let _ = $field; }
    };
    (@child $out:ident, $field:tt, [($first:ident, $second:ident)]) => {
        $out.extend($field.iter().flat_map(|(a, b)| [Node::$first(a), Node::$second(b)]))
    };
    (@child $out:ident, $field:tt, [{$ty:ident}]) => {
        $field.iter().for_each(|element: &$ty| Children::push_children(element, &mut *$out))
    };
    (@child $out:ident, $field:tt, [$ty:ident]) => {
        if !$field.is_empty() {
            $crate::visit_nodes::extend_nodes($out, $field.iter().map(Node::$ty));
        }
    };
    (@child $out:ident, $field:tt, (*$ty:ident)) => {
        if let Some(inner) = $field.as_deref() {
            $crate::visit_nodes::push_node($out, Node::$ty(inner));
        }
    };
    (@child $out:ident, $field:tt, (*{$ty:ident})) => {
        if let Some(inner) = $field.as_deref() {
            Children::push_children(inner as &$ty, $out);
        }
    };
    (@child $out:ident, $field:tt, ({$ty:ident})) => {
        if let Some(inner) = $field.as_ref() {
            Children::push_children(inner as &$ty, $out);
        }
    };
    (@child $out:ident, $field:tt, ($ty:ident)) => {
        if let Some(inner) = $field.as_ref() {
            $crate::visit_nodes::push_node($out, Node::$ty(inner));
        }
    };
    (@child $out:ident, $field:tt, {$ty:ident}) => {
        { let inner: &$ty = $field; Children::push_children(inner, $out); }
    };
    (@child $out:ident, $field:tt, $ty:ident) => {
        $crate::visit_nodes::push_node($out, Node::$ty($field))
    };

    (@span_impl $ty:ident {
        [ $( $wrap:ident($wrap_slot:tt) ),* $(,)? ]
        $( $var:ident { $( $field:ident : $slot:tt ),* $(,)? } ),* $(,)?
    }) => {
        $crate::visit_nodes::visit_nodes!(@span_method $ty);

        impl $ty {
            /// The variant's name, for diagnostics.
            pub fn kind_name(&self) -> &'static str {
                match self {
                    $( $ty::$wrap(_) => stringify!($wrap), )*
                    $( $ty::$var { .. } => stringify!($var), )*
                }
            }
        }

        impl $crate::ast::visit::NodeSpan for $ty {
            fn node_span(&self) -> $crate::error::Span {
                match self {
                    $( $ty::$wrap(wrapped) =>
                        $crate::visit_nodes::visit_nodes!(@span_of wrapped, $wrap_slot), )*
                    $( $ty::$var { span, .. } => *span, )*
                }
            }
        }
    };

    // `Expr::span` leaves out parentheses.
    (@span_method Expr) => {};
    (@span_method $ty:ident) => {
        impl $ty {
            /// The node's byte range in the original SQL.
            pub fn span(&self) -> $crate::error::Span {
                $crate::ast::visit::NodeSpan::node_span(self)
            }
        }
    };
    (@span_impl $ty:ident { $( $field:ident : $slot:tt ),* $(,)? }) => {
        impl NodeSpan for $ty {
            fn node_span(&self) -> Span {
                self.span
            }
        }
    };

    (@span_of $wrapped:ident, _) => { *$wrapped };
    (@span_of $wrapped:ident, $slot:tt) => {
        $crate::ast::visit::NodeSpan::node_span($wrapped)
    };
}

pub(crate) use visit_nodes;

// Out of line: inlined, the reserve-and-copy loop took about 200 bytes at each of the hundreds of
// list fields the tree declares. Callers skip the call for an empty list.
#[inline(never)]
pub(crate) fn extend_nodes<N>(out: &mut Vec<N>, nodes: impl Iterator<Item = N>) {
    out.extend(nodes);
}

// Out of line for the same reason: inlined, the capacity check and growth call took about 60
// bytes at each of the hundreds of single-child fields.
#[inline(never)]
pub(crate) fn push_node<N>(out: &mut Vec<N>, node: N) {
    out.push(node);
}
