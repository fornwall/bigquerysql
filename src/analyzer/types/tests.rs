use super::coercion::kind_cost;
use super::properties::{KeyUse, no_key_type};
use super::supertype::{Arg, Fields, Untyped, ValueSource};
use super::*;
use crate::resolved as r;
use crate::types::sharing_tests::{DEEP, dag};
use crate::types::{StructField, Type};
use std::sync::Arc;

#[test]
fn property_queries_do_not_repeat_the_parts_a_type_shares() {
    let ty = dag(DEEP, Type::Int64);
    assert!(supports_equality(&ty));
    assert!(supports_grouping(&ty));
    assert!(no_key_type(&ty, KeyUse::Partitioning).is_none());
}

#[test]
fn shared_struct_cast_and_assignment_checks_do_not_expand_paths() {
    let from = dag(DEEP, Type::Int64);
    let target = dag(DEEP, Type::Float64);
    assert!(type_is_assignable(&from, &target));
    assert!(super::cast::explicit_cast_allowed(&from, &target));
    let incompatible = structure(vec![(None, target), (None, Type::Json)]);
    let source = structure(vec![(None, from), (None, Type::Int64)]);
    assert!(!type_is_assignable(&source, &incompatible));
    assert!(!super::cast::explicit_cast_allowed(&source, &incompatible));
}

#[test]
fn shared_struct_supertype_construction_preserves_output_sharing() {
    let to = dag(DEEP, Type::Float64);
    let result = common_supertype(&dag(DEEP, Type::Int64), &to).unwrap();
    assert!(result.eq(&to));
    let mut ty = &result;
    for _ in 0..DEEP - 1 {
        let Type::Struct(fields) = ty else {
            unreachable!()
        };
        let (Type::Struct(left), Type::Struct(right)) = (&fields[0].ty, &fields[1].ty) else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(left, right));
        ty = &fields[0].ty;
    }
}

#[test]
fn supertype_memoization_keeps_expression_field_contexts_distinct() {
    let date = structure(vec![(Some("value"), Type::Date)]);
    let string = structure(vec![(Some("value"), Type::String)]);
    let target = structure(vec![(Some("first"), date.clone()), (Some("second"), date)]);
    let source = structure(vec![
        (Some("first"), string.clone()),
        (Some("second"), string.clone()),
    ]);
    let first = r::Expr::MakeStruct {
        fields: vec![r::Expr::literal(
            r::Value::String("2025-01-01".to_string()),
            Type::String,
        )],
        ty: string.clone(),
    };
    let second = r::Expr::MakeStruct {
        fields: vec![r::Expr::ColumnRef {
            column: r::ResolvedColumn::new(1, "table", "value", Type::String),
            is_correlated: false,
        }],
        ty: string,
    };
    let expression = r::Expr::MakeStruct {
        fields: vec![first, second],
        ty: source,
    };
    assert!(!implicitly_coerces_to(&expression, &target));
    let operands = [Operand::plain(&target), Operand::of(&expression)];
    assert!(unify_types(&operands).is_none());
}

#[test]
fn untyped_dominant_fields_strip_shared_aliases_without_expanding_the_type() {
    let dominant = r::Expr::MakeStruct {
        fields: vec![r::Expr::literal(r::Value::Null, Type::Int64)],
        ty: structure(vec![(Some("outer"), Type::Int64)]),
    };
    let other = structure(vec![(Some("other"), dag(DEEP, Type::Int64))]);
    let result = unify_types(&[Operand::of(&dominant), Operand::plain(&other)]).unwrap();
    let Type::Struct(fields) = &result else {
        unreachable!()
    };
    assert_eq!(fields[0].name.as_deref(), Some("outer"));
    let mut ty = &fields[0].ty;
    for _ in 0..DEEP {
        let Type::Struct(fields) = ty else {
            unreachable!()
        };
        assert!(fields.iter().all(|field| field.name.is_none()));
        if let (Type::Struct(left), Type::Struct(right)) = (&fields[0].ty, &fields[1].ty) {
            assert!(Arc::ptr_eq(left, right));
        }
        ty = &fields[0].ty;
    }
    assert_eq!(*ty, Type::Int64);
}

fn scalar_types() -> [Type; 15] {
    [
        Type::Int64,
        Type::Bool,
        Type::Float64,
        Type::String,
        Type::Bytes,
        Type::Date,
        Type::DatePart,
        Type::Timestamp,
        Type::Time,
        Type::Datetime,
        Type::Geography,
        Type::Numeric,
        Type::BigNumeric,
        Type::Json,
        Type::Interval,
    ]
}

fn operand(ty: &Type, literal: bool) -> Operand<'_> {
    Operand {
        ty,
        source: if literal {
            ValueSource::Literal
        } else {
            ValueSource::Expression
        },
        fields: Fields::FromType,
    }
}

fn unify_types(operands: &[Operand<'_>]) -> Option<Type> {
    unify_args(operands.iter().copied().map(Arg::Typed).collect())
}

fn structure(fields: Vec<(Option<&str>, Type)>) -> Type {
    Type::Struct(
        fields
            .into_iter()
            .map(|(name, ty)| StructField {
                name: name.map(str::to_string),
                ty,
            })
            .collect::<Vec<_>>()
            .into(),
    )
}

fn graph_element(graph: &str, table: &str, properties: &[(&str, Type)]) -> Type {
    Type::GraphElement(
        crate::types::GraphElementType::new(
            [graph],
            crate::types::GraphElementKind::Node,
            [table],
            properties
                .iter()
                .map(|(name, ty)| crate::types::GraphPropertyType::new(*name, ty.clone()))
                .collect(),
        )
        .into(),
    )
}

#[test]
fn a_graph_element_coerces_to_one_with_more_properties_of_the_same_graph_and_kind() {
    let node = graph_element("g", "Person", &[("id", Type::Int64)]);
    let edge = Type::GraphElement(
        crate::types::GraphElementType::new(
            ["g"],
            crate::types::GraphElementKind::Edge,
            [""; 0],
            vec![crate::types::GraphPropertyType::new("id", Type::Int64)],
        )
        .into(),
    );
    let with_name = [("id", Type::Int64), ("name", Type::String)];
    assert!(coerces_implicitly(
        &node,
        &graph_element("g", "Person", &with_name)
    ));
    for incompatible in [
        graph_element("other", "Person", &[("id", Type::Int64)]),
        graph_element("g", "Person", &[("id", Type::Float64)]),
        edge,
        Type::Int64,
    ] {
        assert_eq!(common_supertype(&node, &incompatible), None);
        assert!(!coerces_implicitly(&node, &incompatible));
        assert!(!coerces_implicitly(&incompatible, &node));
    }
}

#[test]
fn graph_path_supertypes_union_both_element_kinds_and_admit_nulls() {
    let path = |node, edge_table, edge_property| {
        let Type::GraphElement(node) = node else {
            panic!()
        };
        Type::GraphPath(
            crate::types::GraphPathType {
                node_type: node,
                edge_type: crate::types::GraphElementType::new(
                    ["g"],
                    crate::types::GraphElementKind::Edge,
                    [edge_table],
                    vec![crate::types::GraphPropertyType::new(
                        edge_property,
                        Type::Int64,
                    )],
                )
                .into(),
            }
            .into(),
        )
    };
    let left = path(
        graph_element("g", "Person", &[("id", Type::Int64)]),
        "Owns",
        "since",
    );
    let right = path(
        graph_element("g", "Account", &[("balance", Type::Int64)]),
        "Transfers",
        "amount",
    );
    let union = common_supertype(&left, &right).unwrap();
    let Type::GraphPath(union_path) = &union else {
        panic!()
    };
    assert_eq!(
        union_path.edge_type.element_table_names,
        ["Owns", "Transfers"]
    );
    assert_eq!(union_path.edge_type.property_types.len(), 2);
    assert!(coerces_implicitly(&left, &union));
    assert!(coerces_implicitly(&right, &union));
    assert!(!coerces_implicitly(&union, &left));
    let args = [
        Arg::Untyped(Untyped::Null),
        Arg::Typed(Operand::plain(&union)),
        Arg::Untyped(Untyped::EmptyArray),
    ];
    assert_eq!(unify_args(args[..2].to_vec()), Some(union.clone()));
    assert_eq!(unify_args(args.to_vec()), None);
}

#[test]
fn unification_is_symmetric_and_every_operand_reaches_the_supertype() {
    let types = scalar_types();
    for (left, right) in types
        .iter()
        .flat_map(|left| types.iter().map(move |right| (left, right)))
    {
        assert_eq!(
            kind_cost(left) == kind_cost(right),
            left == right,
            "{left} and {right}"
        );
        for via in types.iter().filter(|via| coerces_implicitly(left, via)) {
            assert!(
                !coerces_implicitly(via, right) || coerces_implicitly(left, right),
                "{left} to {via} to {right}"
            );
        }
        for literals in [[false, false], [false, true], [true, false], [true, true]] {
            let operands = [operand(left, literals[0]), operand(right, literals[1])];
            let supertype = unify_types(&operands);
            let case = format!("{left} and {right}, literals {literals:?}: {supertype:?}");
            assert_eq!(
                unify_types(&[operands[1], operands[0]]),
                supertype,
                "{case}"
            );
            for (operand, to) in operands
                .iter()
                .flat_map(|operand| supertype.iter().map(move |to| (*operand, to)))
            {
                assert!(
                    coerces_implicitly(operand.ty, to) || coerces_by_value(operand, to),
                    "{case}"
                );
            }
        }
    }
}
