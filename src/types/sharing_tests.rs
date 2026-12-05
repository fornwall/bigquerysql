use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::{
    GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, MeasureType, ProtoField,
    ProtoFieldCardinality, ProtoType, StructField, Type,
};

thread_local! {
    static VISITS: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(crate) fn record_visit() {
    VISITS.update(|visits| visits.map(|visits| visits + 1));
}

pub(crate) fn measured<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    assert!(VISITS.replace(Some(0)).is_none());
    let result = operation();
    (result, VISITS.replace(None).unwrap())
}

pub(crate) fn dag(depth: usize, mut leaf: Type) -> Type {
    for _ in 0..depth {
        leaf = Type::Struct(Arc::new(vec![
            StructField::named("left", leaf.clone()),
            StructField::named("right", leaf),
        ]));
    }
    leaf
}

pub(crate) fn hash_of(ty: &Type, argument_key: bool) -> u64 {
    let mut hash = DefaultHasher::new();
    if argument_key {
        ty.hash_argument_key(&mut hash);
    } else {
        ty.hash(&mut hash);
    }
    hash.finish()
}

#[test]
fn shared_type_comparisons_and_hashes_visit_the_graph_once() {
    for depth in [4, 8, 16, 32] {
        let left = dag(depth, Type::Int64);
        let right = dag(depth, Type::Int64);
        for comparison in [
            Type::eq,
            Type::equals,
            Type::equivalent,
            Type::same_argument_key,
        ] {
            let cloned = left.clone();
            assert_eq!(measured(|| comparison(&left, &cloned)), (true, 0));
            let (equal, visits) = measured(|| comparison(&left, &right));
            assert!(equal);
            assert_eq!(visits, depth + 2);
        }
        for argument_key in [false, true] {
            let (left_hash, visits) = measured(|| hash_of(&left, argument_key));
            assert_eq!(visits, depth + 2);
            assert_eq!(left_hash, hash_of(&right, argument_key));
        }
        let (contains, visits) = measured(|| left.contains_measure());
        assert!(!contains);
        assert_eq!(visits, depth + 2);
    }
}

#[test]
fn shared_prefixes_do_not_hide_later_type_disagreements() {
    let prefix = dag(12, Type::Int64);
    let left = Type::Struct(Arc::new(vec![
        StructField::unnamed(prefix.clone()),
        StructField::unnamed(Type::Bool),
    ]));
    let right = Type::Struct(Arc::new(vec![
        StructField::unnamed(prefix),
        StructField::unnamed(Type::Bytes),
    ]));
    for comparison in [
        Type::eq,
        Type::equals,
        Type::equivalent,
        Type::same_argument_key,
    ] {
        assert!(!comparison(&left, &right));
    }
}

fn graph(kind: GraphElementKind, table: &str, ty: Type) -> Arc<GraphElementType> {
    Arc::new(GraphElementType::new_with_element_tables(
        ["graph"],
        kind,
        [table],
        vec![GraphPropertyType::new("value", ty)],
    ))
}

fn proto(ty: Type) -> Type {
    Type::Proto(Arc::new(ProtoType::with_fields(
        "test.Message",
        vec![ProtoField::new(
            "value",
            1,
            ty,
            ProtoFieldCardinality::Optional,
        )],
    )))
}

fn mixed_dag(depth: usize) -> Type {
    let mut ty = Type::Int64;
    for level in 0..depth {
        ty = match level % 5 {
            0 => Type::Array(Arc::new(ty)),
            1 => Type::Range(Arc::new(ty)),
            2 => proto(ty),
            3 => Type::GraphElement(graph(GraphElementKind::Node, "nodes", ty)),
            _ => Type::GraphPath(Arc::new(GraphPathType::new(
                graph(GraphElementKind::Node, "nodes", ty.clone()),
                graph(GraphElementKind::Edge, "edges", ty),
            ))),
        };
        ty = dag(1, ty);
    }
    ty
}

#[test]
fn mixed_type_graphs_share_comparison_and_hash_contexts() {
    for depth in [5, 10, 20] {
        let left = mixed_dag(depth);
        let right = mixed_dag(depth);
        for comparison in [
            Type::eq,
            Type::equals,
            Type::equivalent,
            Type::same_argument_key,
        ] {
            let (equal, visits) = measured(|| comparison(&left, &right));
            assert!(equal);
            assert!(visits <= 4 * depth + 4, "{visits} visits at depth {depth}");
        }
        for argument_key in [false, true] {
            let (hash, visits) = measured(|| hash_of(&left, argument_key));
            assert_eq!(hash, hash_of(&right, argument_key));
            assert!(visits <= 4 * depth + 4, "{visits} visits at depth {depth}");
        }
    }
}

#[test]
fn comparison_policies_preserve_names_provenance_and_nominal_measures() {
    let named = |name| Type::Struct(Arc::new(vec![StructField::named(name, Type::Int64)]));
    let lower = named("field");
    let upper = named("FIELD");
    assert_ne!(lower, upper);
    assert!(lower.equals(&upper));
    assert!(lower.same_argument_key(&upper));
    assert_eq!(hash_of(&lower, true), hash_of(&upper, true));
    assert!(!lower.equals(&named("different")));
    assert!(lower.equivalent(&named("different")));
    let mut comparisons = super::TypeComparisons::default();
    assert!(comparisons.equals(&lower, &upper));
    assert!(!comparisons.exact(&lower, &upper));
    assert_eq!(measured(|| comparisons.exact(&lower, &upper)), (false, 0));
    assert!(comparisons.equivalent(&lower, &upper));
    let unnamed = Type::Struct(Arc::new(vec![StructField::unnamed(Type::Int64)]));
    assert_ne!(unnamed, named(""));
    assert!(unnamed.equals(&named("")));
    assert!(unnamed.same_argument_key(&named("")));
    assert_eq!(hash_of(&unnamed, true), hash_of(&named(""), true));
    assert!(!named("Å").same_argument_key(&named("å")));

    let node = |table, ty| Type::GraphElement(graph(GraphElementKind::Node, table, ty));
    let first = node("first", lower.clone());
    let second = node("second", upper.clone());
    assert_ne!(first, second);
    assert!(first.equals(&second));
    assert!(!first.same_argument_key(&second));
    assert!(!first.same_argument_key(&node("first", upper.clone())));
    let differently_named = node("second", named("different"));
    assert!(!first.equals(&differently_named));
    assert!(first.equivalent(&differently_named));
    let respelled = Type::GraphElement(Arc::new(GraphElementType::new_with_element_tables(
        ["GRAPH"],
        GraphElementKind::Node,
        ["FIRST"],
        vec![GraphPropertyType::new("VALUE", lower.clone())],
    )));
    assert_eq!(first, respelled);
    assert_eq!(hash_of(&first, false), hash_of(&respelled, false));
    assert_eq!(hash_of(&first, true), hash_of(&respelled, true));

    for comparison in [
        Type::eq,
        Type::equals,
        Type::equivalent,
        Type::same_argument_key,
    ] {
        assert!(!comparison(&proto(lower.clone()), &proto(upper.clone())));
    }
    let measure = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    let another = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    assert!(measure.eq(&measure.clone()));
    assert!(!measure.equivalent(&another));
    assert_eq!(measured(|| hash_of(&measure, false)).1, 0);
}

#[test]
fn type_hashes_ignore_sharing_layout_and_calls_observe_mutations() {
    let shared = dag(5, Type::Int64);
    let Type::Struct(fields) = &shared else {
        unreachable!()
    };
    let mut split = shared.clone();
    let Type::Struct(split_fields) = &mut split else {
        unreachable!()
    };
    let split_fields = Arc::make_mut(split_fields);
    split_fields[1].ty = dag(4, Type::Int64);
    assert!(!std::ptr::eq(fields.as_ref(), split_fields));
    assert!(shared.eq(&split));
    for argument_key in [false, true] {
        assert_eq!(
            hash_of(&shared, argument_key),
            hash_of(&split, argument_key)
        );
    }
    let original_hash = hash_of(&split, false);
    let Type::Struct(split_fields) = &mut split else {
        unreachable!()
    };
    Arc::make_mut(split_fields)[1].ty = Type::String;
    assert!(!shared.eq(&split));
    assert!(!shared.equals(&split));
    assert_ne!(original_hash, hash_of(&split, false));
}

#[test]
fn measure_search_stops_at_noncomposite_type_boundaries() {
    let measure = Type::Measure(Arc::new(MeasureType::new(Type::Int64)));
    assert!(dag(8, Type::Array(Arc::new(measure.clone()))).contains_measure());
    for opaque in [
        Type::Range(Arc::new(measure.clone())),
        proto(measure.clone()),
        Type::GraphElement(graph(GraphElementKind::Node, "nodes", measure)),
    ] {
        assert!(!dag(8, opaque).contains_measure());
    }
}
