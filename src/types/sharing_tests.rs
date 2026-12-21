use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use super::{
    GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, MeasureType, ProtoField,
    ProtoFieldCardinality, ProtoType, StructField, Type,
};

/// A type holding `leaf` at `2^depth` paths. At [`DEEP`], a walk that repeats shared parts does
/// not finish.
pub(crate) fn dag(depth: usize, mut leaf: Type) -> Type {
    for _ in 0..depth {
        leaf = Type::Struct(Arc::new(vec![
            StructField::named("left", leaf.clone()),
            StructField::named("right", leaf),
        ]));
    }
    leaf
}

pub(crate) const DEEP: usize = 80;

const COMPARISONS: [fn(&Type, &Type) -> bool; 4] = [
    Type::eq,
    Type::equals,
    Type::equivalent,
    Type::same_argument_key,
];

fn hash_of(ty: &Type) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(ty)
}

#[test]
fn comparing_hashing_and_searching_a_shared_type_finishes() {
    for (left, right, other) in [
        (
            dag(DEEP, Type::Int64),
            dag(DEEP, Type::Int64),
            dag(DEEP, Type::Bool),
        ),
        (
            mixed_dag(DEEP, Type::Int64),
            mixed_dag(DEEP, Type::Int64),
            mixed_dag(DEEP, Type::Bool),
        ),
    ] {
        for comparison in COMPARISONS {
            assert!(comparison(&left, &left.clone()));
            assert!(comparison(&left, &right));
            assert!(!comparison(&left, &other));
        }
        assert_eq!(hash_of(&left), hash_of(&right));
        assert!(!left.contains_measure());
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
    for comparison in COMPARISONS {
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

fn mixed_dag(depth: usize, mut ty: Type) -> Type {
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
fn comparison_policies_preserve_names_provenance_and_nominal_measures() {
    let named = |name| Type::Struct(Arc::new(vec![StructField::named(name, Type::Int64)]));
    let lower = named("field");
    let upper = named("FIELD");
    assert_ne!(lower, upper);
    assert!(lower.equals(&upper));
    assert!(lower.same_argument_key(&upper));
    assert_eq!(hash_of(&lower), hash_of(&upper));
    assert!(!lower.equals(&named("different")));
    assert!(lower.equivalent(&named("different")));
    let mut comparisons = super::TypeComparisons::default();
    assert!(comparisons.equals(&lower, &upper));
    assert!(!comparisons.exact(&lower, &upper));
    assert!(!comparisons.exact(&lower, &upper));
    assert!(comparisons.equivalent(&lower, &upper));
    let unnamed = Type::Struct(Arc::new(vec![StructField::unnamed(Type::Int64)]));
    assert_ne!(unnamed, named(""));
    assert!(unnamed.equals(&named("")));
    assert!(unnamed.same_argument_key(&named("")));
    assert_eq!(hash_of(&unnamed), hash_of(&named("")));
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
    assert_eq!(hash_of(&first), hash_of(&respelled));

    for comparison in COMPARISONS {
        assert!(!comparison(&proto(lower.clone()), &proto(upper.clone())));
    }
    let measure = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    let another = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    assert!(measure.eq(&measure.clone()));
    assert!(!measure.equivalent(&another));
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
    assert_eq!(hash_of(&shared), hash_of(&split));
    let original_hash = hash_of(&split);
    let Type::Struct(split_fields) = &mut split else {
        unreachable!()
    };
    Arc::make_mut(split_fields)[1].ty = Type::String;
    assert!(!shared.eq(&split));
    assert!(!shared.equals(&split));
    assert_ne!(original_hash, hash_of(&split));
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
