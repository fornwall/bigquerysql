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

const COMPARISONS: [fn(&Type, &Type) -> bool; 3] = [Type::eq, Type::equals, Type::equivalent];

#[test]
fn comparing_and_searching_a_shared_type_finishes() {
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
        assert!(!left.contains_measure());
    }
}

fn graph(kind: GraphElementKind, table: &str, ty: Type) -> Arc<GraphElementType> {
    Arc::new(GraphElementType::new(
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
            _ => Type::GraphPath(Arc::new(GraphPathType {
                node_type: graph(GraphElementKind::Node, "nodes", ty.clone()),
                edge_type: graph(GraphElementKind::Edge, "edges", ty),
            })),
        };
        ty = dag(1, ty);
    }
    ty
}

#[test]
fn each_comparison_ignores_its_differences() {
    let named = |name| Type::Struct(Arc::new(vec![StructField::named(name, Type::Int64)]));
    let lower = named("field");
    let upper = named("FIELD");
    assert_ne!(lower, upper);
    assert!(lower.equals(&upper));
    assert!(!lower.equals(&named("different")));
    assert!(lower.equivalent(&named("different")));
    let unnamed = Type::Struct(Arc::new(vec![StructField::unnamed(Type::Int64)]));
    assert_ne!(unnamed, named(""));
    assert!(unnamed.equals(&named("")));

    let node = |table, ty| Type::GraphElement(graph(GraphElementKind::Node, table, ty));
    let first = node("first", lower.clone());
    let second = node("second", upper);
    assert_ne!(first, second);
    assert!(first.equals(&second));
    let differently_named = node("second", named("different"));
    assert!(!first.equals(&differently_named));
    assert!(first.equivalent(&differently_named));
    let respelled = Type::GraphElement(Arc::new(GraphElementType::new(
        ["GRAPH"],
        GraphElementKind::Node,
        ["FIRST"],
        vec![GraphPropertyType::new("VALUE", lower)],
    )));
    assert_eq!(first, respelled);

    let measure = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    let another = Type::Measure(Arc::new(MeasureType::new(dag(24, Type::Int64))));
    assert!(measure.eq(&measure.clone()));
    assert!(!measure.equivalent(&another));
}
