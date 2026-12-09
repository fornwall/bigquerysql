macro_rules! visit_nodes {
    (
        tree { parse }
        nodes { $($nodes:tt)* }
        declared { $($declared:ident),* $(,)? }
        flattened { $($flattened:tt)* }
    ) => {
        visit_nodes!(@half
            [Node] [Children] [as_ref] [as_deref] [iter] []
            [
                /// A borrowed parse tree node of any type, for generic traversal.
                #[derive(Debug, Clone, Copy)]
            ]
            declared [$($declared),*]
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@visitable $($nodes)*);
        visit_nodes!(@dump [$($declared),*] $($nodes)*);
        visit_nodes!(@span [$($declared),*] $($nodes)*);
    };

    (
        tree { resolved }
        nodes { $($nodes:tt)* }
        flattened { $($flattened:tt)* }
    ) => {
        visit_nodes!(@half
            [Node] [Children] [as_ref] [as_deref] [iter] []
            [
                /// A borrowed resolved tree node of any type, for generic traversal.
                ///
                /// A table a query reads arrives as `Node::Scan(Scan::Table(_))`, and a table
                /// a statement targets, such as a DML or `CREATE INDEX` table, as
                /// `Node::TableScan`. [`Node::base_table`] returns the table of both.
                #[derive(Debug, Clone, Copy)]
            ]
            declared []
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@half
            [NodeMut] [ChildrenMut] [as_mut] [as_deref_mut] [iter_mut] [mut]
            [
                /// A mutably borrowed resolved tree node of any type, for generic rewriting.
                #[derive(Debug)]
            ]
            declared []
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@visitable $($nodes)*);
        visit_nodes!(@visitable_mut $($nodes)*);
        visit_nodes!(@variants $($nodes)*);
    };

    (@half
        [$N:ident] [$Children:ident] [$as_ref:ident] [$as_deref:ident] [$iter:ident] $mut:tt
        [$(#[$attr:meta])*]
        declared [$($dec:ident),* $(,)?]
        nodes { $( $ty:ident $body:tt ),* $(,)? }
        flattened { $( $flat:ident $flat_body:tt ),* $(,)? }
    ) => {
        visit_nodes!(@enum [$N] $mut [$(#[$attr])*] $($ty,)* $($dec,)*);

        pub(crate) trait $Children<'a> {
            fn push_children(self, out: &mut Vec<$N<'a>>);
        }

        impl<'a> $N<'a> {
            /// Appends this node's direct children to `out`, in field order.
            pub fn children(self, out: &mut Vec<$N<'a>>) {
                match self {
                    $( $N::$ty(node) => $Children::push_children(node, out), )*
                    $( $N::$dec(node) => $Children::push_children(node, out), )*
                }
            }
        }

        visit_nodes!(@kind [$N] $mut $($ty,)* $($dec,)*);

        $( visit_nodes!(@impl
            [$N] [$Children] [$as_ref] [$as_deref] [$iter] $mut $ty $body); )*
        $( visit_nodes!(@impl
            [$N] [$Children] [$as_ref] [$as_deref] [$iter] $mut $flat $flat_body); )*
    };

    (@enum [$N:ident] [] [$(#[$attr:meta])*] $($ty:ident),* $(,)?) => {
        $(#[$attr])*
        pub enum $N<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a $ty),
            )*
        }
    };
    (@enum [$N:ident] [mut] [$(#[$attr:meta])*] $($ty:ident),* $(,)?) => {
        $(#[$attr])*
        pub enum $N<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a mut $ty),
            )*
        }
    };

    (@kind [$N:ident] [] $($ty:ident),* $(,)?) => {
        impl<'a> $N<'a> {
            /// The node's type name, such as `"Expr"`.
            pub fn kind(self) -> &'static str {
                match self {
                    $( $N::$ty(_) => stringify!($ty), )*
                }
            }

            /// The borrowed node's address, which identifies it within its tree.
            pub fn address(self) -> *const () {
                match self {
                    $( $N::$ty(node) => std::ptr::from_ref(node).cast(), )*
                }
            }
        }
    };
    (@kind [$N:ident] [mut] $($ty:ident),* $(,)?) => {
        impl<'a> $N<'a> {
            /// The node's type name, such as `"Expr"`.
            pub fn kind(&self) -> &'static str {
                match self {
                    $( $N::$ty(_) => stringify!($ty), )*
                }
            }
        }
    };

    (@impl [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] []
        $ty:ident $body:tt
    ) => {
        visit_nodes!(@children_impl
            [$N] [$Children] [$ar] [$ad] [$it] [] [&'a $ty] $ty $body);
    };

    (@impl [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] [mut]
        $ty:ident $body:tt
    ) => {
        visit_nodes!(@children_impl
            [$N] [$Children] [$ar] [$ad] [$it] [mut] [&'a mut $ty] $ty $body);
    };

    (@children_impl
        [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt [$self:ty]
        $ty:ident {
            [ $( $wrap:ident($wrap_slot:tt) ),* $(,)? ]
            $( $var:ident { $( $field:ident : $slot:tt ),* $(,)? } ),* $(,)?
        }
    ) => {
        impl<'a> $Children<'a> for $self {
            fn push_children(self, out: &mut Vec<$N<'a>>) {
                match self {
                    $( $ty::$wrap(node) => visit_nodes!(@child
                        [$N] [$Children] [$ar] [$ad] [$it] $mut
                        out, node, $wrap_slot), )*
                    $( $ty::$var { $($field),* } => {
                        $( visit_nodes!(@child
                            [$N] [$Children] [$ar] [$ad] [$it] $mut
                            out, $field, $slot); )*
                    } )*
                }
            }
        }
    };

    (@children_impl
        [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt [$self:ty]
        $ty:ident { $( $field:ident : $slot:tt ),* $(,)? }
    ) => {
        impl<'a> $Children<'a> for $self {
            #[allow(
                unused_variables,
                reason = "a node type whose slots are all `_` never touches `out`, and \
                          `expect` would go unfulfilled on every expansion that does"
            )]
            fn push_children(self, out: &mut Vec<$N<'a>>) {
                let $ty { $($field),* } = self;
                $( visit_nodes!(@child
                    [$N] [$Children] [$ar] [$ad] [$it] $mut
                    out, $field, $slot); )*
            }
        }
    };

    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, _) => {
        { let _ = $field; }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, [($first:ident, $second:ident)]) => {
        $out.extend($field.$it().flat_map(|(a, b)| [$N::$first(a), $N::$second(b)]))
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, [{$ty:ident}]) => {
        $field.$it().for_each(|element| {
            let _: &$ty = &*element;
            $Children::push_children(element, &mut *$out);
        })
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, [$ty:ident]) => {
        if !$field.is_empty() {
            $crate::visit_nodes::extend_nodes($out, $field.$it().map($N::$ty));
        }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, (*$ty:ident)) => {
        if let Some(inner) = $field.$ad() {
            $crate::visit_nodes::push_node($out, $N::$ty(inner));
        }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, (*{$ty:ident})) => {
        { if let Some(inner) = $field.$ad() {
            let _: &$ty = &*inner;
            $Children::push_children(inner, $out);
        } }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, ({$ty:ident})) => {
        { if let Some(inner) = $field.$ar() {
            let _: &$ty = &*inner;
            $Children::push_children(inner, $out);
        } }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, ($ty:ident)) => {
        if let Some(inner) = $field.$ar() {
            $crate::visit_nodes::push_node($out, $N::$ty(inner));
        }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] []
        $out:ident, $field:tt, {$ty:ident}) => {
        { let inner: &$ty = &*$field; $Children::push_children(inner, $out); }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] [mut]
        $out:ident, $field:tt, {$ty:ident}) => {
        { let inner: &mut $ty = &mut *$field; $Children::push_children(inner, $out); }
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, $ty:ident) => {
        $crate::visit_nodes::push_node($out, $N::$ty($field))
    };

    (@variants $( $ty:ident $body:tt ),* $(,)?) => {
        impl Node<'_> {
            /// Every name [`Node::kind`] can return.
            pub const VARIANTS: &'static [&'static str] = &[ $( stringify!($ty), )* ];
        }
    };

    (@span [$($dec:ident),* $(,)?] $( $ty:ident $body:tt ),* $(,)?) => {
        pub(crate) trait NodeSpan {
            fn node_span(&self) -> Span;
        }

        $( visit_nodes!(@span_impl $ty $body); )*

        impl Node<'_> {
            /// The node's byte range in the original SQL.
            pub fn span(self) -> Span {
                match self {
                    $( Node::$ty(node) => node.node_span(), )*
                    $( Node::$dec(node) => node.node_span(), )*
                }
            }
        }
    };

    (@span_impl $ty:ident {
        [ $( $wrap:ident($wrap_slot:tt) ),* $(,)? ]
        $( $var:ident { $( $field:ident : $slot:tt ),* $(,)? } ),* $(,)?
    }) => {
        impl $ty {
            /// The node's byte range in the original SQL.
            pub fn span(&self) -> $crate::error::Span {
                match self {
                    $( $ty::$wrap(wrapped) =>
                        $crate::visit_nodes::visit_nodes!(@span_of wrapped, $wrap_slot), )*
                    $( $ty::$var { span, .. } => *span, )*
                }
            }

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
                self.span()
            }
        }
    };

    (@span_of $wrapped:ident, _) => { *$wrapped };
    (@span_of $wrapped:ident, $slot:tt) => {
        $crate::ast::visit::NodeSpan::node_span($wrapped)
    };

    (@span_impl $ty:ident { $( $field:ident : $slot:tt ),* $(,)? }) => {
        impl NodeSpan for $ty {
            fn node_span(&self) -> Span {
                self.span
            }
        }
    };

    (@visitable $( $ty:ident $body:tt ),* $(,)?) => {
        $(
            impl Visitable for $ty {
                fn as_node(&self) -> Node<'_> {
                    Node::$ty(self)
                }
            }
        )*
    };

    (@dump [$($dec:ident),* $(,)?] $( $ty:ident $body:tt ),* $(,)?) => {
        impl super::dump::Dump for Node<'_> {
            fn dump(&self, d: &mut super::dump::Dumper) {
                match *self {
                    $( Node::$ty(node) => node.dump(d), )*
                    $( Node::$dec(node) => node.dump(d), )*
                }
            }
        }
    };

    (@visitable_mut $( $ty:ident $body:tt ),* $(,)?) => {
        $(
            impl VisitableMut for $ty {
                fn as_node_mut(&mut self) -> NodeMut<'_> {
                    NodeMut::$ty(self)
                }
            }
        )*
    };

}

pub(crate) use visit_nodes;

// Out of line: inlined, the reserve-and-copy loop took about 200 bytes at each of the hundreds of
// list fields both trees declare. Callers skip the call for an empty list.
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
