use std::cell::RefCell;
use std::fmt::{self, Write as _};
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};

pub(crate) trait SpineNode: Sized + Clone + PartialEq + fmt::Debug {
    fn spine_child(&self) -> Option<&Self>;

    fn clone_with_spine_child(&self, child: Self) -> Self;

    fn eq_without_spine_child(&self, other: &Self) -> bool;

    fn fmt_spine_shell<'a>(&'a self, f: &mut fmt::Formatter<'_>, holes: &Holes<'a>) -> fmt::Result;

    fn spine_next(&self) -> Option<&Self> {
        self.spine_child().filter(|c| c.spine_child().is_some())
    }
}

pub(crate) trait IndirectSpineField: PartialEq + fmt::Debug {
    type Node;

    fn spine_child(&self) -> Option<&Self::Node>;

    fn clone_with_spine_child(&self, child: Self::Node) -> Self;

    fn eq_without_spine_child(&self, other: &Self) -> bool;

    fn fmt_spine_shell<'a>(&'a self, f: &mut fmt::Formatter<'_>, holes: &Holes<'a>) -> fmt::Result;
}

pub(crate) struct IndirectSpineFieldEq<'a, T: ?Sized>(pub(crate) &'a T);

impl<T: IndirectSpineField + ?Sized> PartialEq for IndirectSpineFieldEq<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_without_spine_child(other.0)
    }
}

pub(crate) struct IndirectSpineFieldDebug<'a, 'h, T: ?Sized> {
    pub(crate) value: &'a T,
    pub(crate) holes: &'h Holes<'a>,
}

impl<T: IndirectSpineField + ?Sized> fmt::Debug for IndirectSpineFieldDebug<'_, '_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt_spine_shell(f, self.holes)
    }
}

/// A boxed child on a chain of nested nodes, such as the left operand of a long `a + b + c ...`.
///
/// It dereferences to the node. Its `Clone`, `PartialEq`, `Hash` and `Debug` walk the chain
/// iteratively, so they do not overflow the stack however long the chain grows.
pub struct Spine<T>(Box<T>);

impl<T> Spine<T> {
    /// Boxes `node` as a chain link.
    pub fn new(node: T) -> Self {
        Spine(Box::new(node))
    }
}

impl<T> Deref for Spine<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Spine<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: SpineNode> Clone for Spine<T> {
    fn clone(&self) -> Self {
        Spine::new(clone_spine(&*self.0))
    }
}

impl<T: SpineNode> PartialEq for Spine<T> {
    fn eq(&self, other: &Self) -> bool {
        eq_spine(&*self.0, &*other.0)
    }
}

impl<T: SpineNode + Eq> Eq for Spine<T> {}

pub(crate) trait SpineHash: SpineNode + Hash {
    fn hash_without_spine_child<H: Hasher>(&self, state: &mut H);
}

impl<T: SpineHash> Hash for Spine<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let (nodes, base) = chain(&*self.0);
        nodes.len().hash(state);
        for node in &nodes {
            node.hash_without_spine_child(state);
        }
        base.hash(state);
    }
}

impl<T: SpineNode> fmt::Debug for Spine<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_spine(&*self.0, f)
    }
}

fn chain<T: SpineNode>(head: &T) -> (Vec<&T>, &T) {
    let mut nodes = Vec::new();
    let mut base = head;
    while let Some(child) = base.spine_child() {
        nodes.push(base);
        base = child;
    }
    (nodes, base)
}

fn clone_spine<T: SpineNode>(head: &T) -> T {
    let (nodes, base) = chain(head);
    let mut acc = base.clone();
    for node in nodes.iter().rev() {
        acc = node.clone_with_spine_child(acc);
    }
    acc
}

fn eq_spine<T: SpineNode>(a: &T, b: &T) -> bool {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.spine_next(), b.spine_next()) {
            (Some(x), Some(y)) => {
                if !a.eq_without_spine_child(b) {
                    return false;
                }
                (a, b) = (x, y);
            }
            (None, None) => return a == b,
            _ => return false,
        }
    }
}

fn fmt_spine<T: SpineNode>(head: &T, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let (nodes, base) = chain(head);
    if nodes.is_empty() || !default_options(f) {
        return head.fmt(f);
    }
    if f.alternate() {
        fmt_spine_pretty(&nodes, base, f)
    } else {
        fmt_spine_plain(&nodes, base, f)
    }
}

fn fmt_spine_plain<T: SpineNode>(
    nodes: &[&T],
    base: &T,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let mut shells: Vec<(String, Vec<Option<&dyn fmt::Debug>>)> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let holes = Holes::capturing();
        let mut text = String::new();
        let shown = Shell {
            node: *node,
            holes: &holes,
        };
        write!(text, "{shown:?}")?;
        shells.push((text, holes.into_children()));
    }

    for (text, children) in &shells {
        emit(f, text, children, Half::Descent)?;
    }
    base.fmt(f)?;
    for (text, children) in shells.iter().rev() {
        emit(f, text, children, Half::Ascent)?;
    }
    Ok(())
}

enum Half {
    Descent,
    Ascent,
}

fn emit(
    f: &mut fmt::Formatter<'_>,
    text: &str,
    children: &[Option<&dyn fmt::Debug>],
    half: Half,
) -> fmt::Result {
    let pieces: Vec<&str> = text.split(MARKER).collect();
    assert_eq!(
        pieces.len(),
        children.len() + 1,
        "a shell renders one marker per child"
    );
    let spine = children
        .iter()
        .position(Option::is_none)
        .expect("a shell renders its spine child as a marker");
    let (first, rest) = match half {
        Half::Descent => (0, 0..spine),
        Half::Ascent => (spine + 1, spine + 1..children.len()),
    };
    f.write_str(pieces[first])?;
    for k in rest {
        let child = children[k].expect("only the spine child's marker stands for no child");
        child.fmt(f)?;
        f.write_str(pieces[k + 1])?;
    }
    Ok(())
}

fn fmt_spine_pretty<T: SpineNode>(
    nodes: &[&T],
    base: &T,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let holes = Holes::inline();
    let mut shells: Vec<String> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let mut shell = String::new();
        let shown = Shell {
            node: *node,
            holes: &holes,
        };
        write!(shell, "{shown:#?}")?;
        shells.push(shell);
    }

    let mut out = Pad::new(f);
    let mut indent = 0;
    let mut indents = Vec::with_capacity(shells.len());
    for shell in &shells {
        let prefix = split_at_hole(shell).0;
        out.indent = indent;
        out.write_str(prefix)?;
        indents.push(indent);
        indent += hole_indent(prefix);
    }
    out.indent = indent;
    write!(out, "{base:#?}")?;
    for (shell, indent) in shells.iter().zip(&indents).rev() {
        out.indent = *indent;
        out.write_str(split_at_hole(shell).1)?;
    }
    Ok(())
}

fn hole_indent(prefix: &str) -> usize {
    let line = prefix.rsplit('\n').next().unwrap_or(prefix);
    (line.len() - line.trim_start_matches(' ').len()) / 4
}

fn default_options(f: &fmt::Formatter<'_>) -> bool {
    f.width().is_none()
        && f.precision().is_none()
        && f.align().is_none()
        && f.fill() == ' '
        && !f.sign_plus()
        && !f.sign_minus()
        && !f.sign_aware_zero_pad()
}

const MARKER: char = '\0';

fn split_at_hole(shell: &str) -> (&str, &str) {
    shell
        .split_once(MARKER)
        .expect("a shell renders its spine child as the marker")
}

pub(crate) struct Holes<'a> {
    held: Option<RefCell<Vec<Option<&'a dyn fmt::Debug>>>>,
}

static HOLE: Hole = Hole;

static SOME_HOLE: SomeHole = SomeHole;

impl<'a> Holes<'a> {
    fn inline() -> Self {
        Holes { held: None }
    }

    fn capturing() -> Self {
        Holes {
            held: Some(RefCell::new(Vec::new())),
        }
    }

    pub(crate) fn spine(&self) -> &dyn fmt::Debug {
        if let Some(held) = &self.held {
            held.borrow_mut().push(None);
        }
        &HOLE
    }

    pub(crate) fn spine_in_some(&self) -> &dyn fmt::Debug {
        if let Some(held) = &self.held {
            held.borrow_mut().push(None);
        }
        &SOME_HOLE
    }

    pub(crate) fn at<'b>(&'b self, child: &'a dyn fmt::Debug) -> &'b dyn fmt::Debug {
        match &self.held {
            Some(held) => {
                held.borrow_mut().push(Some(child));
                &HOLE
            }
            None => child,
        }
    }

    fn into_children(self) -> Vec<Option<&'a dyn fmt::Debug>> {
        self.held
            .expect("only a capturing Holes has children to hand back")
            .into_inner()
    }
}

struct Shell<'a, 'h, T> {
    node: &'a T,
    holes: &'h Holes<'a>,
}

impl<T: SpineNode> fmt::Debug for Shell<'_, '_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.node.fmt_spine_shell(f, self.holes)
    }
}

pub(crate) struct HeldShell<F>(pub(crate) F);

impl<F: Fn(&mut fmt::Formatter<'_>) -> fmt::Result> fmt::Debug for HeldShell<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.0)(f)
    }
}

macro_rules! spine_variants {
    (enum $enum:ident, wrapper $wrapper:ident, hashed, $($rest:tt)*) => {
        spine_variants!(@node $enum, $wrapper, $($rest)*);
        spine_variants!(@hash $enum, $($rest)*);
    };

    (enum $enum:ident, wrapper $wrapper:ident, $($rest:tt)*) => {
        spine_variants!(@node $enum, $wrapper, $($rest)*);
    };

    (
        @node $enum:ident, $wrapper:ident,
        chaining {
            $( $variant:ident : $held:ident $($struct:ident)? {
                $( $field:ident : $slot:ident ),* $(,)?
            } ),* $(,)?
        }
        terminal {
            $( $leaf:ident : $leaf_storage:ident $( ( $leaf_value:ident ) )? $( $leaf_struct:ident )?
                $( { $( $leaf_field:ident ),* $(,)? } )? ),* $(,)?
        }
    ) => {
        impl SpineNode for $enum {
            #[expect(unused_variables)]
            fn spine_child(&self) -> Option<&$enum> {
                match self {
                    $(
                        spine_variants!(@pattern $enum, $variant, $held, held $(, $struct)?,
                            { $($field),* }) => {
                            spine_variants!(@bind $held, held $(, $struct)?, { $($field),* });
                            Option::<&$enum>::None
                                $( .or($crate::spine::spine_slot!(link $field, $slot)) )*
                        }
                    )*
                    $(
                        spine_variants!(@terminal_pattern
                            $enum, $leaf, $leaf_storage $(, $leaf_value)? $(, $leaf_struct)?
                            $(, { $($leaf_field),* })?
                        ) => {
                            spine_variants!(@terminal_fields
                                $leaf_storage $(, $leaf_value)? $(, $leaf_struct)?
                                $(, { $($leaf_field),* })?
                            );
                            None
                        }
                    )*
                }
            }

            #[expect(unused_variables)]
            fn clone_with_spine_child(&self, child: $enum) -> $enum {
                match self {
                    $(
                        spine_variants!(@pattern $enum, $variant, $held, held $(, $struct)?,
                            { $($field),* }) => {
                            spine_variants!(@bind $held, held $(, $struct)?, { $($field),* });
                            spine_variants!(@build $enum, $variant, $held $(, $struct)?, {
                                $( $field: $crate::spine::spine_slot!(rebuild
                                    $field, child, $slot, $wrapper
                                ), )*
                            })
                        }
                    )*
                    _ => spine_variants!(@not_a_chain_head $enum),
                }
            }

            #[expect(unused_variables)]
            fn eq_without_spine_child(&self, other: &$enum) -> bool {
                match self {
                    $(
                        spine_variants!(@pattern $enum, $variant, $held, held $(, $struct)?,
                            { $($field),* }) => {
                            spine_variants!(@bind $held, held $(, $struct)?, { $($field),* });
                            let shell = ( $( $crate::spine::spine_slot!(shell $field, $slot), )* );
                            match other {
                                spine_variants!(@pattern $enum, $variant, $held, held
                                    $(, $struct)?, { $($field),* }) => {
                                    spine_variants!(@bind $held, held $(, $struct)?,
                                        { $($field),* });
                                    shell
                                        == ($( $crate::spine::spine_slot!(shell $field, $slot), )*)
                                }
                                _ => false,
                            }
                        }
                    )*
                    _ => false,
                }
            }

            #[expect(unused_variables)]
            fn fmt_spine_shell<'a>(
                &'a self,
                f: &mut fmt::Formatter<'_>,
                h: &Holes<'a>,
            ) -> fmt::Result {
                match self {
                    $(
                        spine_variants!(@pattern $enum, $variant, $held, held $(, $struct)?,
                            { $($field),* }) => {
                            spine_variants!(@bind $held, held $(, $struct)?, { $($field),* });
                            spine_variants!(@fmt_shell f, $variant, $held $(, $struct)?, [
                                $( .field(
                                    stringify!($field),
                                    $crate::spine::spine_slot!(debug $field, h, $slot),
                                ) )*
                            ])
                        }
                    )*
                    _ => spine_variants!(@not_a_chain_head $enum),
                }
            }
        }
    };

    (
        @hash $enum:ident,
        chaining {
            $( $variant:ident : $held:ident $($struct:ident)? {
                $( $field:ident : $slot:ident ),* $(,)?
            } ),* $(,)?
        }
        terminal { $($terminal:tt)* }
    ) => {
        impl SpineHash for $enum {
            #[expect(unused_variables)]
            fn hash_without_spine_child<H: Hasher>(&self, state: &mut H) {
                std::mem::discriminant(self).hash(state);
                match self {
                    $(
                        spine_variants!(@pattern $enum, $variant, $held, held $(, $struct)?,
                            { $($field),* }) => {
                            spine_variants!(@bind $held, held $(, $struct)?, { $($field),* });
                            $( $crate::spine::spine_slot!(hash $field, state, $slot); )*
                        }
                    )*
                    _ => spine_variants!(@not_a_chain_head $enum),
                }
            }
        }
    };

    (@pattern $enum:ident, $variant:ident, record, $held:ident, { $( $field:ident ),* }) => {
        $enum::$variant { $( $field ),* }
    };
    (
        @pattern $enum:ident, $variant:ident, $storage:ident, $held:ident, $struct:ident,
        { $( $field:ident ),* }
    ) => {
        $enum::$variant($held)
    };

    (@bind record, $held:ident, { $( $field:ident ),* }) => {};
    (@bind inline, $held:ident, $struct:ident, { $( $field:ident ),* }) => {
        let $struct { $( $field ),* } = $held;
    };
    (@bind boxed, $held:ident, $struct:ident, { $( $field:ident ),* }) => {
        let $struct { $( $field ),* } = &**$held;
    };

    (@build $enum:ident, $variant:ident, record, { $($fields:tt)* }) => {
        $enum::$variant { $($fields)* }
    };
    (@build $enum:ident, $variant:ident, inline, $struct:ident, { $($fields:tt)* }) => {
        $enum::$variant($struct { $($fields)* })
    };
    (@build $enum:ident, $variant:ident, boxed, $struct:ident, { $($fields:tt)* }) => {
        $enum::$variant(Box::new($struct { $($fields)* }))
    };

    (@fmt_shell $f:ident, $variant:ident, record, [$($fields:tt)*]) => {
        $f.debug_struct(stringify!($variant)) $($fields)* .finish()
    };
    (@fmt_shell $f:ident, $variant:ident, $storage:ident, $struct:ident, [$($fields:tt)*]) => {
        $f.debug_tuple(stringify!($variant))
            .field(&$crate::spine::HeldShell(|$f: &mut fmt::Formatter<'_>| {
                $f.debug_struct(stringify!($struct)) $($fields)* .finish()
            }))
            .finish()
    };

    (@terminal_pattern $enum:ident, $leaf:ident, unit) => { $enum::$leaf };
    (@terminal_pattern $enum:ident, $leaf:ident, tuple) => { $enum::$leaf(_) };
    (@terminal_pattern $enum:ident, $leaf:ident, record, { $( $field:ident ),* }) => {
        $enum::$leaf { $( $field: _, )* }
    };
    (
        @terminal_pattern $enum:ident, $leaf:ident, inline, $struct:ident,
        { $( $field:ident ),* }
    ) => {
        $enum::$leaf($struct { $( $field: _, )* })
    };
    (
        @terminal_pattern $enum:ident, $leaf:ident, boxed, $value:ident, $struct:ident,
        { $( $field:ident ),* }
    ) => {
        $enum::$leaf($value)
    };

    (
        @terminal_fields boxed, $value:ident, $struct:ident,
        { $( $field:ident ),* }
    ) => {
        let $struct { $( $field: _, )* } = &**$value;
    };
    (@terminal_fields $($shape:tt)*) => {};

    (@not_a_chain_head $enum:ident) => {
        unreachable!(
            "a {} without a spine child is never asked to head a chain: `Spine` reaches these \
             methods only through `chain`, which walks `spine_child` and stops at the first \
             `None`",
            stringify!($enum)
        )
    };
}

pub(crate) use spine_variants;

#[rustfmt::skip]
macro_rules! spine_slot {
    (link $field:ident, spine) => { Some(&**$field) };
    (link $field:ident, spine_opt) => { $field.as_deref() };
    (link $field:ident, indirect) => {
        $crate::spine::IndirectSpineField::spine_child($field)
    };
    (link $field:ident, $other:ident) => { None };

    (rebuild $field:ident, $child:ident, spine, $wrapper:ident) => {
        $wrapper::new($child)
    };
    (rebuild $field:ident, $child:ident, spine_opt, $wrapper:ident) => {
        Some($wrapper::new($child))
    };
    (rebuild $field:ident, $child:ident, indirect, $wrapper:ident) => {
        $crate::spine::IndirectSpineField::clone_with_spine_child($field, $child)
    };
    (rebuild $field:ident, $child:ident, copy, $wrapper:ident) => { *$field };
    (rebuild $field:ident, $child:ident, clone, $wrapper:ident) => { $field.clone() };

    (shell $field:ident, spine) => { () };
    (shell $field:ident, spine_opt) => { () };
    (shell $field:ident, indirect) => {
        $crate::spine::IndirectSpineFieldEq($field)
    };
    (shell $field:ident, $other:ident) => { $field };

    (debug $field:ident, $h:ident, spine) => { $h.spine() };
    (debug $field:ident, $h:ident, spine_opt) => { $h.spine_in_some() };
    (debug $field:ident, $h:ident, indirect) => {
        &$crate::spine::IndirectSpineFieldDebug { value: $field, holes: $h }
    };
    (debug $field:ident, $h:ident, $other:ident) => { $h.at($field) };

    (hash $field:ident, $state:ident, spine) => {};
    (hash $field:ident, $state:ident, spine_opt) => {};
    (hash $field:ident, $state:ident, $other:ident) => { $field.hash($state); };
}

pub(crate) use spine_slot;

struct Hole;

impl fmt::Debug for Hole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char(MARKER)
    }
}

struct SomeHole;

impl fmt::Debug for SomeHole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Some").field(&HOLE).finish()
    }
}

struct Pad<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
    indent: usize,
    on_newline: bool,
}

impl<'a, 'b> Pad<'a, 'b> {
    fn new(f: &'a mut fmt::Formatter<'b>) -> Self {
        Pad {
            f,
            indent: 0,
            on_newline: false,
        }
    }
}

impl fmt::Write for Pad<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for line in s.split_inclusive('\n') {
            if self.on_newline {
                for _ in 0..self.indent {
                    self.f.write_str("    ")?;
                }
            }
            self.on_newline = line.ends_with('\n');
            self.f.write_str(line)?;
        }
        Ok(())
    }
}
