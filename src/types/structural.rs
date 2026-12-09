use crate::ascii::EqIgnoreCase as _;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::marker::PhantomData;
use std::sync::Arc;

use crate::ascii::{CaseInsensitiveName, same_names};

use super::{GraphElementType, GraphPathType, ProtoType, StructField, Type};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Comparison {
    Exact,
    Equals,
    Equivalent,
    ArgumentKey,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NodeId {
    Array(*const Type),
    Range(*const Type),
    Struct(*const Vec<StructField>),
    Proto(*const ProtoType),
    GraphElement(*const GraphElementType),
    GraphPath(*const GraphPathType),
}

impl NodeId {
    fn of(ty: &Type) -> Option<Self> {
        match ty {
            Type::Array(element) => Some(Self::Array(Arc::as_ptr(element))),
            Type::Range(element) => Some(Self::Range(Arc::as_ptr(element))),
            Type::Struct(fields) => Some(Self::Struct(Arc::as_ptr(fields))),
            Type::Proto(proto) => Some(Self::Proto(Arc::as_ptr(proto))),
            Type::GraphElement(element) => Some(Self::GraphElement(Arc::as_ptr(element))),
            Type::GraphPath(path) => Some(Self::GraphPath(Arc::as_ptr(path))),
            Type::Int32
            | Type::Int64
            | Type::Uint32
            | Type::Uint64
            | Type::Bool
            | Type::Float32
            | Type::Float64
            | Type::String
            | Type::Bytes
            | Type::Date
            | Type::DatePart
            | Type::NormalizeMode
            | Type::Enum(_)
            | Type::Timestamp
            | Type::Time
            | Type::Datetime
            | Type::Geography
            | Type::Numeric
            | Type::BigNumeric
            | Type::Json
            | Type::Interval
            | Type::Uuid
            | Type::Measure(_) => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct TypePairs(HashSet<(NodeId, NodeId)>);

impl TypePairs {
    pub(crate) fn first_visit(&mut self, left: &Type, right: &Type) -> bool {
        match (NodeId::of(left), NodeId::of(right)) {
            (Some(left), Some(right)) => self.0.insert((left, right)),
            _ => true,
        }
    }
}

#[derive(Clone)]
pub(crate) struct TypeIdentity(pub(crate) Type);

impl PartialEq for TypeIdentity {
    fn eq(&self, other: &Self) -> bool {
        match (NodeId::of(&self.0), NodeId::of(&other.0)) {
            (Some(left), Some(right)) => left == right,
            (None, None) => self.0 == other.0,
            _ => false,
        }
    }
}

impl Eq for TypeIdentity {}

impl Hash for TypeIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match NodeId::of(&self.0) {
            Some(id) => id.hash(state),
            None => self.0.hash(state),
        }
    }
}

#[derive(Default)]
pub(crate) struct TypeComparisons<'a> {
    results: HashMap<(NodeId, NodeId, Comparison), bool>,
    borrowed: PhantomData<&'a Type>,
}

pub(super) fn equal(left: &Type, right: &Type, comparison: Comparison) -> bool {
    TypeComparisons::default().types(left, right, comparison)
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
        if std::ptr::eq(left, right) {
            return true;
        }
        if std::mem::discriminant(left) != std::mem::discriminant(right) {
            return false;
        }
        let key = match (NodeId::of(left), NodeId::of(right)) {
            (Some(a), Some(b)) => {
                if a == b {
                    return true;
                }
                let key = (a, b, comparison);
                if let Some(equal) = self.results.get(&key) {
                    return *equal;
                }
                Some(key)
            }
            _ => None,
        };
        #[cfg(test)]
        super::sharing_tests::record_visit();
        let equal = match (left, right) {
            (Type::Struct(a), Type::Struct(b)) => {
                a.len() == b.len()
                    && a.iter().zip(b.iter()).all(|(a, b)| {
                        let names_equal = match comparison {
                            Comparison::Exact => a.name == b.name,
                            Comparison::Equals | Comparison::ArgumentKey => a
                                .name
                                .as_deref()
                                .unwrap_or("")
                                .eq_ignore_case(b.name.as_deref().unwrap_or("")),
                            Comparison::Equivalent => true,
                        };
                        names_equal && self.types(&a.ty, &b.ty, comparison)
                    })
            }
            (Type::Array(a), Type::Array(b)) | (Type::Range(a), Type::Range(b)) => {
                self.types(a, b, comparison)
            }
            (Type::Proto(a), Type::Proto(b)) => {
                a.descriptor_name == b.descriptor_name
                    && a.fields.len() == b.fields.len()
                    && a.fields.iter().zip(b.fields.iter()).all(|(a, b)| {
                        a.name == b.name
                            && a.number == b.number
                            && a.cardinality == b.cardinality
                            && a.extension == b.extension
                            && self.types(&a.ty, &b.ty, Comparison::Exact)
                    })
            }
            (Type::GraphElement(a), Type::GraphElement(b)) => self.element_fields(a, b, comparison),
            (Type::GraphPath(a), Type::GraphPath(b)) => {
                self.elements(a.node_type(), b.node_type(), comparison)
                    && self.elements(a.edge_type(), b.edge_type(), comparison)
            }
            (Type::Enum(a), Type::Enum(b)) => a == b,
            (Type::Measure(a), Type::Measure(b)) => a == b,
            _ => match left {
                Type::Int32
                | Type::Int64
                | Type::Uint32
                | Type::Uint64
                | Type::Bool
                | Type::Float32
                | Type::Float64
                | Type::String
                | Type::Bytes
                | Type::Date
                | Type::DatePart
                | Type::NormalizeMode
                | Type::Timestamp
                | Type::Time
                | Type::Datetime
                | Type::Geography
                | Type::Numeric
                | Type::BigNumeric
                | Type::Json
                | Type::Interval
                | Type::Uuid => true,
                Type::Enum(_)
                | Type::Array(_)
                | Type::Struct(_)
                | Type::Proto(_)
                | Type::Range(_)
                | Type::GraphElement(_)
                | Type::GraphPath(_)
                | Type::Measure(_) => unreachable!("the type discriminants match"),
            },
        };
        if let Some(key) = key {
            self.results.insert(key, equal);
        }
        equal
    }

    fn elements(
        &mut self,
        left: &'a GraphElementType,
        right: &'a GraphElementType,
        comparison: Comparison,
    ) -> bool {
        if std::ptr::eq(left, right) {
            return true;
        }
        let key = (
            NodeId::GraphElement(std::ptr::from_ref(left)),
            NodeId::GraphElement(std::ptr::from_ref(right)),
            comparison,
        );
        if let Some(equal) = self.results.get(&key) {
            return *equal;
        }
        #[cfg(test)]
        super::sharing_tests::record_visit();
        let equal = self.element_fields(left, right, comparison);
        self.results.insert(key, equal);
        equal
    }

    fn element_fields(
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum HashKey {
    Type(NodeId, Comparison),
    Element(*const GraphElementType, Comparison),
}

#[derive(Default)]
struct Hashes(HashMap<HashKey, u64>);

pub(super) fn hash(ty: &Type, comparison: Comparison, state: &mut impl Hasher) {
    if NodeId::of(ty).is_some() {
        Hashes::default().ty(ty, comparison).hash(state);
    } else {
        std::mem::discriminant(ty).hash(state);
        match ty {
            Type::Enum(enum_type) => enum_type.hash(state),
            Type::Measure(measure) => measure.hash(state),
            _ => {}
        }
    }
}

impl Hashes {
    fn ty(&mut self, ty: &Type, comparison: Comparison) -> u64 {
        let key = NodeId::of(ty).map(|id| HashKey::Type(id, comparison));
        if let Some(hash) = key.and_then(|key| self.0.get(&key)) {
            return *hash;
        }
        #[cfg(test)]
        super::sharing_tests::record_visit();
        let mut state = DefaultHasher::new();
        std::mem::discriminant(ty).hash(&mut state);
        match ty {
            Type::Struct(fields) => {
                fields.len().hash(&mut state);
                for field in fields.iter() {
                    match comparison {
                        Comparison::Exact => field.name.hash(&mut state),
                        Comparison::Equals | Comparison::ArgumentKey => {
                            let name = field.name.as_deref().unwrap_or("");
                            name.len().hash(&mut state);
                            CaseInsensitiveName(name).hash(&mut state);
                        }
                        Comparison::Equivalent => {}
                    }
                    self.ty(&field.ty, comparison).hash(&mut state);
                }
            }
            Type::Array(element) | Type::Range(element) => {
                self.ty(element, comparison).hash(&mut state);
            }
            Type::Proto(proto) => {
                proto.descriptor_name.hash(&mut state);
                proto.fields.len().hash(&mut state);
                for field in &proto.fields {
                    field.name.hash(&mut state);
                    field.number.hash(&mut state);
                    field.cardinality.hash(&mut state);
                    field.extension.hash(&mut state);
                    self.ty(&field.ty, Comparison::Exact).hash(&mut state);
                }
            }
            Type::GraphElement(element) => {
                self.element(element, comparison).hash(&mut state);
            }
            Type::GraphPath(path) => {
                self.element(path.node_type(), comparison).hash(&mut state);
                self.element(path.edge_type(), comparison).hash(&mut state);
            }
            Type::Enum(enum_type) => enum_type.hash(&mut state),
            Type::Measure(measure) => measure.hash(&mut state),
            Type::Int32
            | Type::Int64
            | Type::Uint32
            | Type::Uint64
            | Type::Bool
            | Type::Float32
            | Type::Float64
            | Type::String
            | Type::Bytes
            | Type::Date
            | Type::DatePart
            | Type::NormalizeMode
            | Type::Timestamp
            | Type::Time
            | Type::Datetime
            | Type::Geography
            | Type::Numeric
            | Type::BigNumeric
            | Type::Json
            | Type::Interval
            | Type::Uuid => {}
        }
        let hash = state.finish();
        if let Some(key) = key {
            self.0.insert(key, hash);
        }
        hash
    }

    fn element(&mut self, element: &GraphElementType, comparison: Comparison) -> u64 {
        let comparison = match comparison {
            Comparison::ArgumentKey => Comparison::Exact,
            other => other,
        };
        let key = HashKey::Element(std::ptr::from_ref(element), comparison);
        if let Some(hash) = self.0.get(&key) {
            return *hash;
        }
        #[cfg(test)]
        super::sharing_tests::record_visit();
        let mut state = DefaultHasher::new();
        element.graph_reference().len().hash(&mut state);
        for part in element.graph_reference() {
            part.len().hash(&mut state);
            CaseInsensitiveName(part).hash(&mut state);
        }
        element.element_kind().hash(&mut state);
        if comparison == Comparison::Exact {
            element.element_table_names().len().hash(&mut state);
            for name in element.element_table_names() {
                name.len().hash(&mut state);
                CaseInsensitiveName(name).hash(&mut state);
            }
        }
        element.property_types().len().hash(&mut state);
        for property in element.property_types() {
            property.name().len().hash(&mut state);
            CaseInsensitiveName(property.name()).hash(&mut state);
            self.ty(property.ty(), comparison).hash(&mut state);
        }
        let hash = state.finish();
        self.0.insert(key, hash);
        hash
    }
}

pub(super) fn find_composite_leaf(
    ty: &Type,
    arrays: bool,
    mut predicate: impl FnMut(&Type) -> bool,
) -> Option<&Type> {
    let mut pending = Vec::new();
    let mut next = Some(ty);
    let mut seen = HashSet::new();
    while let Some(ty) = next.take().or_else(|| pending.pop()) {
        if let Some(id) = NodeId::of(ty)
            && !seen.insert(id)
        {
            continue;
        }
        #[cfg(test)]
        super::sharing_tests::record_visit();
        match ty {
            Type::Struct(fields) => {
                if let Some((first, rest)) = fields.split_first() {
                    next = Some(&first.ty);
                    pending.extend(rest.iter().rev().map(|field| &field.ty));
                }
            }
            Type::Array(element) if arrays => next = Some(element),
            _ if predicate(ty) => return Some(ty),
            _ => {}
        }
    }
    None
}
