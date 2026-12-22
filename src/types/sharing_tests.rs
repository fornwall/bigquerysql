use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use super::{
    GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType, MeasureType, StructField,
    Type,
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

fn graph(kind: GraphElementKind, table: &str, ty: Type) -> Arc<GraphElementType> {
    Arc::new(GraphElementType::new_with_element_tables(
        ["graph"],
        kind,
        [table],
        vec![GraphPropertyType::new("value", ty)],
    ))
}

fn mixed_dag(depth: usize, mut ty: Type) -> Type {
    for level in 0..depth {
        ty = match level % 4 {
            0 => Type::Array(Arc::new(ty)),
            1 => Type::Range(Arc::new(ty)),
            2 => Type::GraphElement(graph(GraphElementKind::Node, "nodes", ty)),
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

    let measure = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    let another = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    assert!(measure.eq(&measure.clone()));
    assert!(!measure.equivalent(&another));
}
