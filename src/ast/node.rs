//! The `node!` macro, which defines syntax node types together with their children and their
//! line in [`Visitable::debug_string`](super::visit::Visitable::debug_string).
//!
//! `Name { fields }` defines a struct with a `span`. A plain field holds child nodes: a node, a
//! kind (below), or a `Box`, `Spine`, `Option`, `Vec` or pair of them. The children are walked
//! and rendered in the order of the fields. `-field` is data outside the tree, and `+field` is
//! data that the node's line shows as a [`Modifier`].
//!
//! The line starts with the type's name or with the label after `as`, a string or a closure from
//! the SQL and the node's span to one, in which the fields are in scope as references. A node with
//! an empty label has no line of its own.
//!
//! `enum Name { variants }` defines a node with a `span` in each `Variant { fields }`, which
//! takes a label as a struct does. `Variant(Node)` wraps another node, and has its span and no
//! line unless the enum has a label.
//!
//! `list Name { Item }` defines a struct whose only field is `items: Vec<Item>`, and which
//! dereferences to them.
//!
//! `kind Name { variants }` defines a part of the node that holds it, whose fields count as that
//! node's own. Its [`name`](Kind::name) is the variant's name or label.

use super::visit::Node;
use super::*;
use crate::spine::SpineNode;
use std::borrow::Cow;

macro_rules! node {
    ($(
        $(#[$attr:meta])* $($head:ident)+ { $($body:tt)* } $(as $label:expr)?
    ),+ $(,)?) => {$(
        $crate::ast::node::define_node! {
            [$(#[$attr])*] [$($label)?] $($head)+ { $($body)* }
        }
    )+};
}

macro_rules! define_node {
    ([$(#[$attr:meta])*] [$($label:expr)?] enum $name:ident { $(
        $(#[$doc:meta])* $variant:ident
        $(($wrapped:ty))?
        $({ $(
            $(-$data:ident)? $(+$modifier:ident)? $($child:ident)? : $field_ty:ty
        ),* $(,)? })?
        $(as $variant_label:expr)?
    ),+ $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug)]
        pub enum $name {$(
            $(#[$doc])*
            #[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
            $variant $(($wrapped))? $({
                $($($data)? $($modifier)? $($child)?: $field_ty,)*
                span: $crate::error::Span,
            })?,
        )+}

        impl $crate::ast::visit::SyntaxNode for $name {
            fn node_span(&self) -> $crate::error::Span {
                #[allow(unused_imports, reason = "a variant need not wrap a node")]
                use $crate::ast::visit::SyntaxNode as _;
                match self {$(
                    $($name::$variant(node) => {
                        (node as &$wrapped).node_span()
                    })?
                    $($name::$variant { $($($data: _,)? $($modifier: _,)? $($child: _,)?)* span } => {
                        *span
                    })?
                )+}
            }

            #[allow(unused_variables, reason = "a label need not use every field")]
            fn label(&self, sql: &str) -> String {
                #[allow(unused_imports, reason = "a node need not show a field")]
                use $crate::ast::node::Modifier as _;
                let wrapper = $crate::ast::node::label!("" $(, $label)?);
                match self {$(
                    $name::$variant
                        $(($crate::ast::node::first!(node $wrapped)))?
                        $({ $($($data)? $($modifier)? $($child)?,)* span })?
                    => {
                        $(let span = &(node as &$wrapped).node_span();)?
                        let label = $crate::ast::node::label!(
                            @variant [$($wrapped)?] wrapper,
                            stringify!($variant) $(, $variant_label)?
                        );
                        $crate::ast::node::with_modifiers(
                            $crate::ast::node::Label::text(label, sql, *span),
                            &[$($($($modifier.text(stringify!($modifier)).as_deref(),)?)*)?],
                        )
                    }
                )+}
            }

            fn push_children<'a>(&'a self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                match self {$(
                    $($name::$variant(node) => {
                        $crate::ast::node::Nodes::push_nodes(node as &$wrapped, out);
                    })?
                    $($name::$variant { $($($data: _,)? $($modifier: _,)? $($child,)?)* span: _ } => {
                        $($($crate::ast::node::Nodes::push_nodes($child, out);)?)*
                    })?
                )+}
            }
        }

        $crate::ast::node::define_node!(@span $name);
        $crate::ast::node::define_node!(@nodes $name);
    };

    ([$(#[$attr:meta])*] [] kind $name:ident { $(
        $(#[$doc:meta])* $variant:ident
        $(($wrapped:ty))?
        $({ $($(-$data:ident)? $($child:ident)? : $field_ty:ty),* $(,)? })?
        $(as $label:literal)?
    ),+ $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug)]
        pub enum $name {$(
            $(#[$doc])*
            #[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
            $variant $(($wrapped))? $({ $($($data)? $($child)?: $field_ty,)* })?,
        )+}

        impl $crate::ast::node::Kind for $name {
            fn name(&self) -> &'static str {
                match self {$(
                    $name::$variant { .. } => {
                        $crate::ast::node::label!(stringify!($variant) $(, $label)?)
                    }
                )+}
            }
        }

        impl $crate::ast::node::Nodes for $name {
            #[allow(unreachable_patterns, reason = "every variant may hold nodes")]
            fn push_nodes<'a>(&'a self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                match self {
                    $(
                        $($name::$variant(node) => {
                            $crate::ast::node::Nodes::push_nodes(node as &$wrapped, out);
                        })?
                        $($name::$variant { $($($data: _,)? $($child,)?)* } => {
                            $($($crate::ast::node::Nodes::push_nodes($child, out);)?)*
                        })?
                    )+
                    _ => {}
                }
            }
        }
    };

    ([$(#[$attr:meta])*] [$($label:expr)?] $name:ident { $(
        $(#[$doc:meta])*
        $(-$data:ident)? $(+$modifier:ident)? $($child:ident)? : $field_ty:ty
    ),* $(,)? }) => {
        $(#[$attr])*
        #[derive(Debug)]
        pub struct $name {
            $(
                $(#[$doc])*
                #[allow(missing_docs, reason = "fields are named after GoogleSQL's parse tree")]
                pub $($data)? $($modifier)? $($child)?: $field_ty,
            )*
            /// The byte range of this node in the original SQL.
            pub span: $crate::error::Span,
        }

        impl $crate::ast::visit::SyntaxNode for $name {
            fn node_span(&self) -> $crate::error::Span {
                self.span
            }

            #[allow(unused_variables, reason = "a label need not use every field")]
            fn label(&self, sql: &str) -> String {
                #[allow(unused_imports, reason = "a node need not show a field")]
                use $crate::ast::node::Modifier as _;
                let $name { $($($data)? $($modifier)? $($child)?,)* span } = self;
                let label = $crate::ast::node::label!(stringify!($name) $(, $label)?);
                $crate::ast::node::with_modifiers(
                    $crate::ast::node::Label::text(label, sql, *span),
                    &[$($($modifier.text(stringify!($modifier)).as_deref(),)?)*],
                )
            }

            #[allow(unused_variables, reason = "a node may have no children")]
            fn push_children<'a>(&'a self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                $($($crate::ast::node::Nodes::push_nodes(&self.$child, out);)?)*
            }
        }

        $crate::ast::node::define_node!(@nodes $name);
    };

    ([$(#[$attr:meta])*] [$($label:expr)?] list $name:ident { $item:ty }) => {
        $crate::ast::node::define_node! {
            [$(#[$attr])*] [$($label)?] $name { items: Vec<$item> }
        }

        impl std::ops::Deref for $name {
            type Target = [$item];

            fn deref(&self) -> &[$item] {
                &self.items
            }
        }

        /// The node spans from the first of its items, of which there is at least one, to the last.
        impl From<Vec<$item>> for $name {
            fn from(items: Vec<$item>) -> Self {
                Self {
                    span: $crate::ast::visit::list_span(&items),
                    items,
                }
            }
        }

        impl From<(Vec<$item>, $crate::error::Span)> for $name {
            fn from((items, span): (Vec<$item>, $crate::error::Span)) -> Self {
                Self { items, span }
            }
        }

        impl<'a> IntoIterator for &'a $name {
            type Item = &'a $item;
            type IntoIter = std::slice::Iter<'a, $item>;

            fn into_iter(self) -> Self::IntoIter {
                self.items.iter()
            }
        }
    };

    // `Expr::span` leaves out parentheses.
    (@span Expr) => {};
    (@span $name:ident) => {
        impl $name {
            /// The node's byte range in the original SQL.
            pub fn span(&self) -> $crate::error::Span {
                $crate::ast::visit::SyntaxNode::node_span(self)
            }
        }
    };

    (@nodes $name:ident) => {
        impl $crate::ast::node::Nodes for $name {
            fn push_nodes<'a>(&'a self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                $crate::ast::node::push_node(out, $crate::ast::visit::Node::$name(self));
            }
        }
    };
}

/// The label if there is one, or else the default.
macro_rules! label {
    ($default:expr) => {
        $default
    };
    ($default:expr, $label:expr) => {
        $label
    };
    (@variant [] $wrapper:expr, $($label:tt)*) => {
        $crate::ast::node::label!($($label)*)
    };
    (@variant [$wrapped:ty] $wrapper:expr, $($label:tt)*) => {
        $wrapper
    };
}

/// The first of two tokens.
macro_rules! first {
    ($first:tt $second:ty) => {
        $first
    };
}

pub(super) use {define_node, first, label, node};

/// `label(modifier, modifier)`, or only the label without modifiers.
pub(super) fn with_modifiers<'a>(
    label: impl Into<Cow<'a, str>>,
    modifiers: &[Option<&str>],
) -> String {
    let label = label.into();
    let modifiers: Vec<&str> = modifiers.iter().copied().flatten().collect();
    if modifiers.is_empty() {
        label.into_owned()
    } else {
        format!("{label}({})", modifiers.join(", "))
    }
}

/// A field's value that its node's line can show.
pub(super) trait Modifier {
    /// What the line shows, if anything; `field` is the field's name.
    fn text(&self, field: &str) -> Option<String>;
}

/// A flag shows its field's name when it is set.
impl Modifier for bool {
    fn text(&self, field: &str) -> Option<String> {
        self.then(|| field.to_string())
    }
}

impl Modifier for CreateHead {
    fn text(&self, _: &str) -> Option<String> {
        let words = [
            self.scope.label(),
            self.is_or_replace.then_some("is_or_replace"),
            self.is_if_not_exists.then_some("is_if_not_exists"),
        ];
        let words = Vec::from_iter(words.into_iter().flatten());
        (!words.is_empty()).then(|| words.join(", "))
    }
}

impl Modifier for AnySomeAll {
    fn text(&self, _: &str) -> Option<String> {
        Some(self.keyword().to_string())
    }
}

macro_rules! modifiers {
    ($(|$field:tt, $label:ident| $text:expr => $($ty:ident),*;)*) => {$($(
        impl Modifier for $ty {
            fn text(&self, $field: &str) -> Option<String> {
                Option::from(self.label()).map(|$label: &str| $text)
            }
        }
    )*)*};
}

modifiers! {
    |_, label| label.to_string() => BoundaryType, FrameUnit, GraphLabelOp, GraphNodeReferenceKind,
        OrderingDirection, SqlSecurity, UnpivotNullFilter;
    |_, label| label.to_lowercase() => LoadInsertionMode;
    |field, label| format!("{field}={label}") => DropMode, GeneratedMode, InsertMode,
        MergeMatchType, StoredMode;
}

/// The label a node definition gives after `as`.
pub(super) trait Label<'a> {
    fn text(self, sql: &str, span: Span) -> Cow<'a, str>;
}

impl<'a> Label<'a> for &'a str {
    fn text(self, _: &str, _: Span) -> Cow<'a, str> {
        self.into()
    }
}

impl Label<'_> for String {
    fn text(self, _: &str, _: Span) -> Cow<'static, str> {
        self.into()
    }
}

impl<F: FnOnce(&str, Span) -> String> Label<'_> for F {
    fn text(self, sql: &str, span: Span) -> Cow<'static, str> {
        self(sql, span).into()
    }
}

/// The nodes a field holds.
pub(crate) trait Nodes: Send + Sync {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>);
}

/// Nodes of any types, which only the walks over the tree read.
pub struct Content(pub(crate) Box<dyn Nodes>);

// `Debug` as a supertrait of `Nodes` would keep the code of every node's `Debug`, 200 kB, in a program
// that never calls it.
impl std::fmt::Debug for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut nodes = Vec::new();
        self.push_nodes(&mut nodes);
        f.debug_list().entries(nodes).finish()
    }
}

impl Nodes for Content {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        self.0.push_nodes(out);
    }
}

impl Nodes for () {
    fn push_nodes<'a>(&'a self, _: &mut Vec<Node<'a>>) {}
}

/// Appends `node` to `out`, out of line because inlining it grows each of the hundreds of fields
/// that hold a node by about 60 bytes.
#[inline(never)]
pub(super) fn push_node<'a>(out: &mut Vec<Node<'a>>, node: Node<'a>) {
    out.push(node);
}

impl<T: Nodes> Nodes for Box<T> {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        (**self).push_nodes(out);
    }
}

impl<T: Nodes + SpineNode> Nodes for Spine<T> {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        (**self).push_nodes(out);
    }
}

impl<T: Nodes> Nodes for Option<T> {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        if let Some(value) = self {
            value.push_nodes(out);
        }
    }
}

impl<T: Nodes> Nodes for Vec<T> {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        out.reserve(self.len());
        for value in self {
            value.push_nodes(out);
        }
    }
}

impl<A: Nodes, B: Nodes> Nodes for (A, B) {
    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        self.0.push_nodes(out);
        self.1.push_nodes(out);
    }
}

/// The variants of a `kind`.
pub(super) trait Kind {
    /// The variant's name, or its label where it has one.
    fn name(&self) -> &'static str;
}
