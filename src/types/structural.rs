//! Comparing and searching nested types.
//!
//! Types share their parts behind `Arc`s, so one type can hold another at exponentially many
//! paths. The walks here visit each `STRUCT` once.

use crate::ascii::{AsciiCase as _, same_names};
use crate::hash::HashSet;
use std::mem::discriminant;
use std::sync::Arc;

use super::{GraphElementType, StructField, Type};

/// Which differences between two types count.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Comparison {
    /// All of them.
    Exact,
    /// All but the case of field names, whether an empty field name is written, and the element
    /// tables of graph elements.
    Equals,
    /// All but field names and the element tables of graph elements.
    Equivalent,
}

/// The pairs of `STRUCT`s that a walk over two types at once has reached.
#[derive(Default)]
pub(crate) struct VisitedStructs(HashSet<[*const Vec<StructField>; 2]>);

impl VisitedStructs {
    /// Whether the walk had not reached `left` with `right` before.
    pub(crate) fn insert(
        &mut self,
        left: &Arc<Vec<StructField>>,
        right: &Arc<Vec<StructField>>,
    ) -> bool {
        self.0.insert([Arc::as_ptr(left), Arc::as_ptr(right)])
    }
}

pub(super) fn equal(left: &Type, right: &Type, comparison: Comparison) -> bool {
    discriminant(left) == discriminant(right)
        && (left.is_simple_type()
            || equal_parts(left, right, comparison, &mut VisitedStructs::default()))
}

fn equal_parts(
    left: &Type,
    right: &Type,
    comparison: Comparison,
    visited: &mut VisitedStructs,
) -> bool {
    match (left, right) {
        (Type::Array(a), Type::Array(b)) | (Type::Range(a), Type::Range(b)) => {
            Arc::ptr_eq(a, b) || equal_parts(a, b, comparison, visited)
        }
        (Type::Struct(a), Type::Struct(b)) => {
            // A pair reached before is equal, or else the walk would have ended there.
            if Arc::ptr_eq(a, b) || !visited.insert(a, b) {
                return true;
            }
            a.len() == b.len()
                && a.iter().zip(&**b).all(|(a, b)| {
                    let same_name = match comparison {
                        Comparison::Exact => a.name == b.name,
                        Comparison::Equals => (a.name.as_deref().unwrap_or(""))
                            .eq_ignore_case(b.name.as_deref().unwrap_or("")),
                        Comparison::Equivalent => true,
                    };
                    same_name && equal_parts(&a.ty, &b.ty, comparison, visited)
                })
        }
        (Type::GraphElement(a), Type::GraphElement(b)) => {
            Arc::ptr_eq(a, b) || equal_elements(a, b, comparison, visited)
        }
        (Type::GraphPath(a), Type::GraphPath(b)) => {
            Arc::ptr_eq(a, b)
                || equal_elements(&a.node_type, &b.node_type, comparison, visited)
                    && equal_elements(&a.edge_type, &b.edge_type, comparison, visited)
        }
        (Type::Enum(a), Type::Enum(b)) => a.name == b.name,
        (Type::Measure(a), Type::Measure(b)) => Arc::ptr_eq(a, b),
        _ => discriminant(left) == discriminant(right),
    }
}

fn equal_elements(
    left: &GraphElementType,
    right: &GraphElementType,
    comparison: Comparison,
    visited: &mut VisitedStructs,
) -> bool {
    same_names(&left.graph_reference, &right.graph_reference)
        && left.kind == right.kind
        && (comparison != Comparison::Exact
            || same_names(&left.element_table_names, &right.element_table_names))
        && left.property_types.len() == right.property_types.len()
        && left
            .property_types
            .iter()
            .zip(&right.property_types)
            .all(|(a, b)| {
                a.name.eq_ignore_case(&b.name) && equal_parts(&a.ty, &b.ty, comparison, visited)
            })
}

impl PartialEq for GraphElementType {
    fn eq(&self, other: &Self) -> bool {
        equal_elements(
            self,
            other,
            Comparison::Exact,
            &mut VisitedStructs::default(),
        )
    }
}

impl Eq for GraphElementType {}

impl Type {
    /// The first part of the type that `matches`, reading the fields of `STRUCT`s and, if
    /// `arrays`, the elements of `ARRAY`s in place of the `STRUCT` or `ARRAY` itself.
    pub(crate) fn find_leaf(
        &self,
        arrays: bool,
        matches: &mut dyn FnMut(&Type) -> bool,
    ) -> Option<&Type> {
        fn find<'t>(
            ty: &'t Type,
            arrays: bool,
            matches: &mut dyn FnMut(&Type) -> bool,
            visited: &mut VisitedStructs,
        ) -> Option<&'t Type> {
            match ty {
                Type::Struct(fields) if visited.insert(fields, fields) => {
                    (fields.iter()).find_map(|field| find(&field.ty, arrays, matches, visited))
                }
                Type::Struct(_) => None,
                Type::Array(element) if arrays => find(element, arrays, matches, visited),
                _ => matches(ty).then_some(ty),
            }
        }
        find(self, arrays, matches, &mut VisitedStructs::default())
    }
}
