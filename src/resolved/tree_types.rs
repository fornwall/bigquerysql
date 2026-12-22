//! The types of the resolved tree and the visit of their fields.
//!
//! [`tree_types!`] takes plain struct and enum definitions and generates [`Fields`] from
//! them, so a type's fields are listed once. [`Field`] says what a field's type holds: a
//! child node, a value whose fields count as the holder's own, or nothing to visit.
//! [`super::visit`] sorts the types into those three groups.

use super::dump::Dumper;
use super::visit::{Node, NodeMut};
use super::{ResolvedColumn, ScanSpine, SharedColumns};

/// Receives the child nodes and columns in the fields of a node.
pub(super) trait Visitor<'a> {
    /// Whether [`column`](Self::column) does anything; if not, shared schemas stay unflattened.
    const VISITS_COLUMNS: bool = false;

    fn node(&mut self, _node: Node<'a>) {}

    fn nodes(&mut self, nodes: impl Iterator<Item = Node<'a>>) {
        nodes.for_each(|node| self.node(node));
    }

    fn column(&mut self, _column: &'a ResolvedColumn) {}

    /// Receives a column in a field marked `as read`.
    fn read_column(&mut self, column: &'a ResolvedColumn) {
        self.column(column);
    }
}

/// [`Visitor`] of mutably borrowed fields.
pub(super) trait VisitorMut<'a> {
    /// Whether [`column`](Self::column) does anything; if not, shared schemas stay shared.
    const VISITS_COLUMNS: bool = false;

    fn node(&mut self, _node: NodeMut<'a>) {}

    fn nodes(&mut self, nodes: impl Iterator<Item = NodeMut<'a>>) {
        nodes.for_each(|node| self.node(node));
    }

    fn column(&mut self, _column: &'a mut ResolvedColumn) {}
}

/// A type [`tree_types!`] defines: visits or writes each of its fields in declaration order.
pub(super) trait Fields {
    /// The name of an enum's variant, or nothing for a struct.
    fn variant(&self) -> &'static str;
    fn write_fields<'a>(&'a self, d: &mut Dumper<'a>);
    fn visit_fields<'a, V: Visitor<'a>>(&'a self, visitor: &mut V);
    fn visit_fields_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V);
}

/// The type of a field; by default it holds nothing to visit or write.
pub(super) trait Field {
    /// Writes a field that is always present: between brackets, it needs no name.
    fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        self.write_item(d.expected(name), d);
    }

    /// Writes a field that may be absent, or without a name an item of a list.
    fn write_item<'a>(&'a self, _name: &'static str, _d: &mut Dumper<'a>) {}

    fn write_slice<'a>(slice: &'a [Self], name: &'static str, d: &mut Dumper<'a>)
    where
        Self: Sized,
    {
        d.list(name, slice);
    }

    fn visit<'a, V: Visitor<'a>>(&'a self, _visitor: &mut V) {}
    fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, _visitor: &mut V) {}

    fn visit_slice<'a, V: Visitor<'a>>(slice: &'a [Self], visitor: &mut V)
    where
        Self: Sized,
    {
        slice.iter().for_each(|item| item.visit(visitor));
    }

    fn visit_slice_mut<'a, V: VisitorMut<'a>>(slice: &'a mut [Self], visitor: &mut V)
    where
        Self: Sized,
    {
        slice.iter_mut().for_each(|item| item.visit_mut(visitor));
    }
}

/// Defines tree types from struct and enum definitions with public fields. A column field
/// followed by `as read` is one the node reads, and appears in
/// [`Node::referenced_columns`].
macro_rules! tree_types {
    () => {};

    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $( $(#[$field_meta:meta])* pub $field:ident: $ty:ty $(as $read:ident)?, )*
        }
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone)]
        #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: $ty, )*
        }

        // Not derived: the derive moves out of an `Arc<dyn _>` field (rust-lang/rust#31740).
        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                $( PartialEq::eq(&self.$field, &other.$field) )&&*
            }
        }

        impl $crate::resolved::tree_types::Fields for $name {
            fn variant(&self) -> &'static str {
                ""
            }

            fn write_fields<'a>(&'a self, d: &mut $crate::resolved::dump::Dumper<'a>) {
                $( $crate::resolved::tree_types::Field::write(&self.$field, stringify!($field), d); )*
            }

            fn visit_fields<'a, V: $crate::resolved::tree_types::Visitor<'a>>(&'a self, visitor: &mut V) {
                let $name { $($field),* } = self;
                $( tree_types!(@visit $field, visitor $(, $read)?); )*
            }

            fn visit_fields_mut<'a, V: $crate::resolved::tree_types::VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
                let $name { $($field),* } = self;
                $( $crate::resolved::tree_types::Field::visit_mut($field, visitor); )*
            }
        }

        tree_types! { $($rest)* }
    };

    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident $(($inner:ty))? $({
                    $( $(#[$field_meta:meta])* $field:ident: $ty:ty $(as $read:ident)?, )*
                })?,
            )*
        }
        $($rest:tt)*
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant $(($inner))? $({ $( $(#[$field_meta])* $field: $ty, )* })?,
            )*
        }

        impl $crate::resolved::tree_types::Fields for $name {
            fn variant(&self) -> &'static str {
                match self {
                    $( $name::$variant { .. } => stringify!($variant), )*
                }
            }

            fn write_fields<'a>(&'a self, d: &mut $crate::resolved::dump::Dumper<'a>) {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        $( <$inner as $crate::resolved::tree_types::Field>::write(inner, "", d); )?
                        $($( $crate::resolved::tree_types::Field::write($field, stringify!($field), d); )*)?
                    }
                )*}
            }

            fn visit_fields<'a, V: $crate::resolved::tree_types::Visitor<'a>>(&'a self, visitor: &mut V) {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        $( <$inner as $crate::resolved::tree_types::Field>::visit(inner, visitor); )?
                        $($( tree_types!(@visit $field, visitor $(, $read)?); )*)?
                    }
                )*}
            }

            fn visit_fields_mut<'a, V: $crate::resolved::tree_types::VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        $( <$inner as $crate::resolved::tree_types::Field>::visit_mut(inner, visitor); )?
                        $($( $crate::resolved::tree_types::Field::visit_mut($field, visitor); )*)?
                    }
                )*}
            }
        }

        tree_types! { $($rest)* }
    };

    (@name $name:ident $ty:ty) => { $name };

    (@visit $field:ident, $visitor:ident) => {
        $crate::resolved::tree_types::Field::visit($field, $visitor)
    };
    (@visit $field:ident, $visitor:ident, read) => {
        $crate::resolved::tree_types::Field::visit(
            $field,
            &mut $crate::resolved::tree_types::Reads(&mut *$visitor),
        )
    };
}

pub(super) use tree_types;

/// Passes the columns of a field marked `as read` to [`Visitor::read_column`].
pub(super) struct Reads<'v, V>(pub(super) &'v mut V);

impl<'a, V: Visitor<'a>> Visitor<'a> for Reads<'_, V> {
    fn column(&mut self, column: &'a ResolvedColumn) {
        self.0.read_column(column);
    }
}

impl Field for ResolvedColumn {
    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        d.column(name, self);
    }

    fn write_slice<'a>(slice: &'a [Self], name: &'static str, d: &mut Dumper<'a>) {
        d.columns(name, slice);
    }

    fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
        visitor.column(self);
    }

    fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
        visitor.column(self);
    }
}

impl Field for SharedColumns {
    fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        self[..].write(name, d);
    }

    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        d.columns(name, self);
    }

    fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
        if V::VISITS_COLUMNS {
            self.iter().for_each(|column| visitor.column(column));
        }
    }

    fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
        if V::VISITS_COLUMNS {
            self.make_mut()
                .iter_mut()
                .for_each(|column| visitor.column(column));
        }
    }
}

impl<T: Field> Field for [T] {
    fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        if !self.is_empty() {
            self.write_item(name, d);
        }
    }

    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        T::write_slice(self, name, d);
    }

    fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
        if !self.is_empty() {
            T::visit_slice(self, visitor);
        }
    }

    fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
        if !self.is_empty() {
            T::visit_slice_mut(self, visitor);
        }
    }
}

impl<T: Field> Field for Option<T> {
    fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        self.write_item(name, d);
    }

    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        if let Some(value) = self {
            value.write_item(name, d);
        }
    }

    fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
        if let Some(value) = self {
            value.visit(visitor);
        }
    }

    fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
        if let Some(value) = self {
            value.visit_mut(visitor);
        }
    }
}

/// Visits an owning pointer as what it points to.
macro_rules! owners {
    ($( [$($generics:tt)*] $ty:ty; )*) => {$(
        impl<$($generics)*> Field for $ty {
            fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                (**self).write(name, d);
            }

            fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                (**self).write_item(name, d);
            }

            fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
                (**self).visit(visitor);
            }

            fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
                (**self).visit_mut(visitor);
            }
        }
    )*};
}

owners! {
    [T: Field] Vec<T>;
    [T: Field + ?Sized] Box<T>;
    [] ScanSpine;
}
