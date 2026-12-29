//! The types of the resolved tree and the visit of their fields.
//!
//! [`tree_types!`] takes plain struct and enum definitions and generates [`Fields`] from
//! them, so a type's fields are listed once. [`Field`] says what a field's type holds: a
//! child node, a value whose fields count as the holder's own, or nothing to visit.
//! [`super::visit`] sorts the types into those three groups.

use super::dump::Dumper;
use super::visit::{Node, NodeMut};
use super::{ResolvedColumn, Scan, Spine};

/// Collects what a visit of mutably borrowed fields is to find.
pub(super) struct VisitorMut<'v, 'a> {
    /// The child nodes.
    pub(super) nodes: &'v mut Vec<NodeMut<'a>>,
    /// The columns, whether the node reads or produces them.
    pub(super) columns: Option<&'v mut Vec<&'a mut ResolvedColumn>>,
}

/// A type [`tree_types!`] defines: visits or writes each of its fields in declaration order.
pub(super) trait Fields {
    /// The name of an enum's variant, or nothing for a struct.
    fn variant(&self) -> &'static str;
    fn write_fields<'a>(&'a self, d: &mut Dumper<'a>);
    fn push_children<'a>(&'a self, out: &mut Vec<Node<'a>>);
    fn push_columns_read<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>);
    fn visit_fields_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>);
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

    /// Appends the node the field is, or those that a part of the holder has.
    fn push_nodes<'a>(&'a self, _out: &mut Vec<Node<'a>>) {}

    /// Appends the columns that a part of the holder reads.
    fn push_read_by_part<'a>(&'a self, _out: &mut Vec<&'a ResolvedColumn>) {}

    /// Appends the columns of a field marked `as read`.
    fn push_columns<'a>(&'a self, _out: &mut Vec<&'a ResolvedColumn>) {}

    fn visit_mut<'a>(&'a mut self, _visitor: &mut VisitorMut<'_, 'a>) {}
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

        impl $crate::resolved::tree_types::Fields for $name {
            fn variant(&self) -> &'static str {
                ""
            }

            fn write_fields<'a>(&'a self, d: &mut $crate::resolved::dump::Dumper<'a>) {
                $( $crate::resolved::tree_types::Field::write(&self.$field, stringify!($field), d); )*
            }

            fn push_children<'a>(&'a self, out: &mut Vec<$crate::resolved::visit::Node<'a>>) {
                $( $crate::resolved::tree_types::Field::push_nodes(&self.$field, out); )*
            }

            fn push_columns_read<'a>(&'a self, out: &mut Vec<&'a $crate::resolved::ResolvedColumn>) {
                $( tree_types!(@read &self.$field, out $(, $read)?); )*
            }

            fn visit_fields_mut<'a>(&'a mut self, visitor: &mut $crate::resolved::tree_types::VisitorMut<'_, 'a>) {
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
        #[derive(Debug)]
        #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant $(($inner))? $({ $( $(#[$field_meta])* $field: $ty, )* })?,
            )*
        }

        // Not derived: unoptimized, the frame of the derived function holds the fields of every
        // variant, and the clone of a long chain of operators recurses once for each operator.
        impl Clone for $name {
            fn clone(&self) -> Self {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        let clone_variant = || $name::$variant
                            $((<$inner as Clone>::clone(inner)))?
                            $({ $($field: Clone::clone($field)),* })?;
                        clone_variant()
                    }
                )*}
            }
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

            fn push_children<'a>(&'a self, out: &mut Vec<$crate::resolved::visit::Node<'a>>) {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        $( <$inner as $crate::resolved::tree_types::Field>::push_nodes(inner, out); )?
                        $($( $crate::resolved::tree_types::Field::push_nodes($field, out); )*)?
                    }
                )*}
            }

            fn push_columns_read<'a>(&'a self, out: &mut Vec<&'a $crate::resolved::ResolvedColumn>) {
                match self {$(
                    $name::$variant $((tree_types!(@name inner $inner)))? $({ $($field),* })? => {
                        $( <$inner as $crate::resolved::tree_types::Field>::push_read_by_part(inner, out); )?
                        $($( tree_types!(@read $field, out $(, $read)?); )*)?
                    }
                )*}
            }

            fn visit_fields_mut<'a>(&'a mut self, visitor: &mut $crate::resolved::tree_types::VisitorMut<'_, 'a>) {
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

    (@read $field:expr, $out:ident) => {
        $crate::resolved::tree_types::Field::push_read_by_part($field, $out)
    };
    (@read $field:expr, $out:ident, read) => {
        $crate::resolved::tree_types::Field::push_columns($field, $out)
    };
}

pub(super) use tree_types;

impl Field for ResolvedColumn {
    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        d.column(name, self);
    }

    fn write_slice<'a>(slice: &'a [Self], name: &'static str, d: &mut Dumper<'a>) {
        d.columns(name, slice);
    }

    fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
        if let Some(columns) = &mut visitor.columns {
            columns.push(self);
        }
    }

    fn push_columns<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
        out.push(self);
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

    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        self.iter().for_each(|item| item.push_nodes(out));
    }

    fn push_read_by_part<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
        self.iter().for_each(|item| item.push_read_by_part(out));
    }

    fn push_columns<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
        self.iter().for_each(|item| item.push_columns(out));
    }

    fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
        self.iter_mut().for_each(|item| item.visit_mut(visitor));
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

    fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
        self.iter().for_each(|value| value.push_nodes(out));
    }

    fn push_read_by_part<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
        self.iter().for_each(|value| value.push_read_by_part(out));
    }

    fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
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

            fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
                (**self).push_nodes(out);
            }

            fn push_read_by_part<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
                (**self).push_read_by_part(out);
            }

            fn push_columns<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
                (**self).push_columns(out);
            }

            fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
                (**self).visit_mut(visitor);
            }
        }
    )*};
}

owners! {
    [T: Field] Vec<T>;
    [T: Field + ?Sized] Box<T>;
    [] Spine<Scan>;
}
