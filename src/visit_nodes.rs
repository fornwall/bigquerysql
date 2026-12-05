macro_rules! visit_nodes {
    (
        tree { parse }
        nodes { $($nodes:tt)* }
        declared { $($declared:ident),* $(,)? }
        flattened { $($flattened:tt)* }
    ) => {
        visit_nodes!(@half
            [Node] [Children] [as_ref] [as_deref] [iter] []
            [#[derive(Debug, Clone, Copy)]]
            declared [$($declared),*]
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@visitable [dumped] $($nodes)*);
        visit_nodes!(@span [$($declared),*] $($nodes)*);
    };

    (
        tree { resolved }
        nodes { $($nodes:tt)* }
        flattened { $($flattened:tt)* }
    ) => {
        visit_nodes!(@half
            [Node] [Children] [as_ref] [as_deref] [iter] []
            [#[derive(Debug, Clone, Copy)]]
            declared []
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@half
            [NodeMut] [ChildrenMut] [as_mut] [as_deref_mut] [iter_mut] [mut]
            [#[derive(Debug)]]
            declared []
            nodes { $($nodes)* }
            flattened { $($flattened)* }
        );
        visit_nodes!(@visitable [plain] $($nodes)*);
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
            $( $ty(&'a $ty), )*
        }
    };
    (@enum [$N:ident] [mut] [$(#[$attr:meta])*] $($ty:ident),* $(,)?) => {
        $(#[$attr])*
        pub enum $N<'a> {
            $( $ty(&'a mut $ty), )*
        }
    };

    (@kind [$N:ident] [] $($ty:ident),* $(,)?) => {
        impl<'a> $N<'a> {
            pub fn kind(self) -> &'static str {
                match self {
                    $( $N::$ty(_) => stringify!($ty), )*
                }
            }

            pub fn address(self) -> *const () {
                match self {
                    $( $N::$ty(node) => std::ptr::from_ref(node).cast(), )*
                }
            }
        }
    };
    (@kind [$N:ident] [mut] $($ty:ident),* $(,)?) => {
        impl<'a> $N<'a> {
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
        $out.extend($field.$it().map($N::$ty))
    };
    (@child [$N:ident] [$Children:ident] [$ar:ident] [$ad:ident] [$it:ident] $mut:tt
        $out:ident, $field:tt, (*$ty:ident)) => {
        $out.extend($field.$ad().map($N::$ty))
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
        $out.extend($field.$ar().map($N::$ty))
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
        $out.push($N::$ty($field))
    };

    (@variants $( $ty:ident $body:tt ),* $(,)?) => {
        impl Node<'_> {
            pub const VARIANTS: &'static [&'static str] = &[ $( stringify!($ty), )* ];
        }
    };

    (@span [$($dec:ident),* $(,)?] $( $ty:ident $body:tt ),* $(,)?) => {
        pub(crate) trait NodeSpan {
            fn node_span(&self) -> Span;
        }

        $( visit_nodes!(@span_impl $ty $body); )*

        impl Node<'_> {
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
            pub fn span(&self) -> Span {
                match self {
                    $( $ty::$wrap(wrapped) =>
                        visit_nodes!(@span_of wrapped, $wrap_slot), )*
                    $( $ty::$var { span, .. } => *span, )*
                }
            }

            pub fn kind_name(&self) -> &'static str {
                match self {
                    $( $ty::$wrap(_) => stringify!($wrap), )*
                    $( $ty::$var { .. } => stringify!($var), )*
                }
            }
        }

        impl NodeSpan for $ty {
            fn node_span(&self) -> Span {
                self.span()
            }
        }
    };

    (@span_of $wrapped:ident, _) => { *$wrapped };
    (@span_of $wrapped:ident, $slot:ident) => { $wrapped.node_span() };

    (@span_impl $ty:ident { $( $field:ident : $slot:tt ),* $(,)? }) => {
        impl NodeSpan for $ty {
            fn node_span(&self) -> Span {
                self.span
            }
        }
    };

    (@visitable [$flavour:ident] $( $ty:ident $body:tt ),* $(,)?) => {
        $(
            visit_nodes!(@visitable_impl [$flavour] $ty);
        )*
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

    (@visitable_impl [dumped] $ty:ident) => {
        impl Visitable for $ty {
            fn as_node(&self) -> Node<'_> {
                Node::$ty(self)
            }

            fn debug_string(&self, src: &str) -> String {
                super::dump::dump_root(self, src)
            }

            fn debug_string_without_snippets(&self, src: &str) -> String {
                super::dump::dump_root_without_snippets(self, src)
            }
        }
    };

    (@visitable_impl [plain] $ty:ident) => {
        impl Visitable for $ty {
            fn as_node(&self) -> Node<'_> {
                Node::$ty(self)
            }
        }
    };
}

pub(crate) use visit_nodes;
