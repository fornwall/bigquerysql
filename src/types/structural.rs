//! Comparing, hashing and searching nested types.
//!
//! Types share their parts behind `Arc`s, so one type can hold another at exponentially many
//! paths. The walks here visit each shared part once.

use crate::ascii::{CaseInsensitiveName, EqIgnoreCase as _, same_names};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem::{Discriminant, discriminant};
use std::sync::Arc;

use super::{GraphElementType, Type};

/// Which differences between two types count.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Comparison {
    /// All of them.
    Exact,
    /// All but the case of field names, whether an empty field name is written, and the element
    /// tables of graph elements.
    Equals,
    /// All but field names and the element tables of graph elements.
    Equivalent,
    /// As `Equals`, but graph elements compare as in `Exact`.
    ArgumentKey,
}

/// The address of the allocation `ty` shares with its clones; `None` for a plain scalar.
fn shared_address(ty: &Type) -> Option<*const ()> {
    Some(match ty {
        Type::Array(element) | Type::Range(element) => Arc::as_ptr(element).cast(),
        Type::Struct(fields) => Arc::as_ptr(fields).cast(),
        Type::Enum(enum_type) => Arc::as_ptr(enum_type).cast(),
        Type::Proto(proto) => Arc::as_ptr(proto).cast(),
        Type::GraphElement(element) => Arc::as_ptr(element).cast(),
        Type::GraphPath(path) => Arc::as_ptr(path).cast(),
        Type::Measure(measure) => Arc::as_ptr(measure).cast(),
        _ => return None,
    })
}

type IdentityKey = (Discriminant<Type>, Option<*const ()>);

fn identity(ty: &Type) -> IdentityKey {
    (discriminant(ty), shared_address(ty))
}

/// A type as the key of something computed from it: equal for clones, but not for equal types
/// that share no allocation.
#[derive(Clone)]
pub(crate) struct TypeIdentity(pub(crate) Type);

impl PartialEq for TypeIdentity {
    fn eq(&self, other: &Self) -> bool {
        identity(&self.0) == identity(&other.0)
    }
}

impl Eq for TypeIdentity {}

impl Hash for TypeIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        identity(&self.0).hash(state);
    }
}

/// The pairs of types that a walk over two types at once has visited.
#[derive(Default)]
pub(crate) struct TypePairs(HashSet<(IdentityKey, IdentityKey)>);

impl TypePairs {
    pub(crate) fn first_visit(&mut self, left: &Type, right: &Type) -> bool {
        let pair = (identity(left), identity(right));
        pair.0.1.is_none() || pair.1.1.is_none() || self.0.insert(pair)
    }
}

pub(super) fn equal(left: &Type, right: &Type, comparison: Comparison) -> bool {
    match (shared_address(left), shared_address(right)) {
        (Some(_), Some(_)) => TypeComparisons::default().types(left, right, comparison),
        _ => discriminant(left) == discriminant(right),
    }
}

/// Comparisons of types that live for `'a`, remembering their results by address.
#[derive(Default)]
pub(crate) struct TypeComparisons<'a> {
    results: HashMap<(*const (), *const (), Comparison), bool>,
    borrowed: PhantomData<&'a Type>,
}

impl<'a> TypeComparisons<'a> {
    pub(crate) fn exact(&mut self, left: &'a Type, right: &'a Type) -> bool {
        self.types(left, right, Comparison::Exact)
    }

    pub(crate) fn equals(&mut self, left: &'a Type, right: &'a Type) -> bool {
        self.types(left, right, Comparison::Equals)
    }

    pub(crate) fn equivalent(&mut self, left: &'a Type, right: &'a Type) -> bool {
        self.types(left, right, Comparison::Equivalent)
    }

    fn types(&mut self, left: &'a Type, right: &'a Type, comparison: Comparison) -> bool {
        if discriminant(left) != discriminant(right) {
            return false;
        }
        let (Some(a), Some(b)) = (shared_address(left), shared_address(right)) else {
            return true;
        };
        self.remember(a, b, comparison, |this| match (left, right) {
            (Type::Struct(a), Type::Struct(b)) => {
                a.len() == b.len()
                    && a.iter().zip(b.iter()).all(|(a, b)| {
                        let same_name = match comparison {
                            Comparison::Exact => a.name == b.name,
                            Comparison::Equals | Comparison::ArgumentKey => a
                                .name
                                .as_deref()
                                .unwrap_or("")
                                .eq_ignore_case(b.name.as_deref().unwrap_or("")),
                            Comparison::Equivalent => true,
                        };
                        same_name && this.types(&a.ty, &b.ty, comparison)
                    })
            }
            (Type::Array(a), Type::Array(b)) | (Type::Range(a), Type::Range(b)) => {
                this.types(a, b, comparison)
            }
            (Type::Proto(a), Type::Proto(b)) => {
                a.descriptor_name == b.descriptor_name
                    && a.fields.len() == b.fields.len()
                    && a.fields.iter().zip(&b.fields).all(|(a, b)| {
                        a.name == b.name
                            && a.number == b.number
                            && a.cardinality == b.cardinality
                            && a.extension == b.extension
                            && this.types(&a.ty, &b.ty, Comparison::Exact)
                    })
            }
            (Type::GraphElement(a), Type::GraphElement(b)) => this.graph_elements(a, b, comparison),
            (Type::GraphPath(a), Type::GraphPath(b)) => [
                (a.node_type(), b.node_type()),
                (a.edge_type(), b.edge_type()),
            ]
            .into_iter()
            .all(|(a, b)| {
                this.remember(
                    Arc::as_ptr(a).cast(),
                    Arc::as_ptr(b).cast(),
                    comparison,
                    |this| this.graph_elements(a, b, comparison),
                )
            }),
            (Type::Enum(a), Type::Enum(b)) => a == b,
            (Type::Measure(a), Type::Measure(b)) => a == b,
            _ => unreachable!("the discriminants match and plain scalars have no address"),
        })
    }

    fn remember(
        &mut self,
        left: *const (),
        right: *const (),
        comparison: Comparison,
        compare: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        if left == right {
            return true;
        }
        let key = (left, right, comparison);
        if let Some(&equal) = self.results.get(&key) {
            return equal;
        }
        let equal = compare(self);
        self.results.insert(key, equal);
        equal
    }

    pub(super) fn graph_elements(
        &mut self,
        left: &'a GraphElementType,
        right: &'a GraphElementType,
        comparison: Comparison,
    ) -> bool {
        let comparison = match comparison {
            Comparison::ArgumentKey => Comparison::Exact,
            other => other,
        };
        same_names(left.graph_reference(), right.graph_reference())
            && left.element_kind() == right.element_kind()
            && (comparison != Comparison::Exact
                || same_names(left.element_table_names(), right.element_table_names()))
            && left.property_types().len() == right.property_types().len()
            && left
                .property_types()
                .iter()
                .zip(right.property_types())
                .all(|(a, b)| {
                    a.name().eq_ignore_case(b.name()) && self.types(a.ty(), b.ty(), comparison)
                })
    }
}

/// Hashes the outermost level of `ty`, since hashing all of it would repeat its shared parts.
/// Types that are equal under any [`Comparison`] but `Equivalent` hash alike.
pub(super) fn hash(mut ty: &Type, state: &mut impl Hasher) {
    discriminant(ty).hash(state);
    while let Type::Array(element) | Type::Range(element) = ty {
        ty = element;
        discriminant(ty).hash(state);
    }
    match ty {
        Type::Struct(fields) => {
            for field in fields.iter() {
                CaseInsensitiveName(field.name.as_deref().unwrap_or("")).hash(state);
                discriminant(&field.ty).hash(state);
            }
        }
        Type::Enum(enum_type) => enum_type.descriptor_name.hash(state),
        Type::Proto(proto) => proto.descriptor_name.hash(state),
        Type::GraphElement(element) => element.hash(state),
        Type::GraphPath(path) => path.hash(state),
        Type::Measure(measure) => measure.hash(state),
        _ => {}
    }
}

impl Type {
    /// The first part of the type that `matches`, reading the fields of `STRUCT`s and, if
    /// `arrays`, the elements of `ARRAY`s in place of the `STRUCT` or `ARRAY` itself.
    pub(crate) fn find_leaf(
        &self,
        arrays: bool,
        mut matches: impl FnMut(&Type) -> bool,
    ) -> Option<&Type> {
        fn find<'t>(
            ty: &'t Type,
            arrays: bool,
            matches: &mut dyn FnMut(&Type) -> bool,
            visited: &mut HashSet<*const Vec<super::StructField>>,
        ) -> Option<&'t Type> {
            match ty {
                Type::Struct(fields) => {
                    if !visited.insert(Arc::as_ptr(fields)) {
                        return None;
                    }
                    fields
                        .iter()
                        .find_map(|field| find(&field.ty, arrays, matches, visited))
                }
                Type::Array(element) if arrays => find(element, arrays, matches, visited),
                _ => matches(ty).then_some(ty),
            }
        }
        if self.is_composite() {
            find(self, arrays, &mut matches, &mut HashSet::new())
        } else {
            matches(self).then_some(self)
        }
    }
}
