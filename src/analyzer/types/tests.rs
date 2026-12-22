use super::coercion::kind_cost;
use super::properties::{KeyUse, no_key_type};
use super::supertype::{Arg, ArgSet, Fields, Untyped, ValueSource, unify_set};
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
fn shared_property_search_preserves_boundaries_and_first_culprit() {
    let ty = structure(vec![
        (None, dag(8, Type::Int64)),
        (None, array(Type::Float64)),
        (None, Type::Json),
    ]);
    let Type::Struct(fields) = &ty else {
        unreachable!()
    };
    assert!(!supports_equality(&ty));
    assert!(!supports_grouping(&ty));
    let Type::Array(element) = &fields[1].ty else {
        unreachable!()
    };
    assert!(std::ptr::eq(
        no_key_type(&ty, KeyUse::Partitioning).unwrap(),
        element.as_ref()
    ));
    assert!(std::ptr::eq(
        no_key_type(&ty, KeyUse::Grouping).unwrap(),
        &fields[2].ty
    ));
    assert!(supports_grouping(&array(Type::Float64)));
    assert!(!supports_equality(&array(Type::Int64)));
    assert!(supports_grouping(&range(Type::Json)));
    assert!(supports_equality(&range(Type::Json)));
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
    let mut set = ArgSet::default();
    for operand in operands {
        set.insert(Arg::Typed(*operand), false);
    }
    unify_set(&set)
}

fn supertype(types: &[Type]) -> Option<Type> {
    unify_types(&types.iter().map(Operand::plain).collect::<Vec<_>>())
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

fn struct_of(ty: Type) -> Type {
    structure(vec![(Some("a"), ty)])
}

fn array(element: Type) -> Type {
    Type::Array(Arc::new(element))
}

fn range(element: Type) -> Type {
    Type::Range(Arc::new(element))
}

fn graph_element(graph: &str, table: &str, properties: &[(&str, Type)]) -> Type {
    Type::GraphElement(
        crate::types::GraphElementType::new_with_element_tables(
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
fn graph_supertypes_preserve_provenance_for_semantically_equal_elements_and_containers() {
    let person = graph_element("g", "Person", &[("id", Type::Int64)]);
    let account = graph_element("g", "Account", &[("id", Type::Int64)]);
    assert_ne!(person, account);
    assert!(person.equals(&account));
    assert!(person.equivalent(&account));
    let union = common_supertype(&person, &account).unwrap();
    let Type::GraphElement(element) = &union else {
        panic!()
    };
    assert_eq!(element.element_table_names(), ["Account", "Person"]);
    assert_eq!(
        common_supertype(&array(person.clone()), &array(account.clone())),
        Some(array(union.clone()))
    );
    assert_eq!(
        supertype(&[struct_of(person), struct_of(account)]),
        Some(struct_of(union))
    );
}

#[test]
fn graph_supertypes_reject_other_graphs_kinds_and_inconsistent_property_types() {
    let node = graph_element("g", "Person", &[("id", Type::Int64)]);
    let edge = Type::GraphElement(
        crate::types::GraphElementType::new(
            ["g"],
            crate::types::GraphElementKind::Edge,
            vec![crate::types::GraphPropertyType::new("id", Type::Int64)],
        )
        .into(),
    );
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
fn graph_arrays_still_require_equivalent_element_types() {
    let person = graph_element(
        "g",
        "Person",
        &[("id", Type::Int64), ("name", Type::String)],
    );
    let account = graph_element("g", "Account", &[("id", Type::Int64)]);
    assert_eq!(
        supertype(&[array(person.clone()), array(account.clone())]),
        None
    );
    assert!(!array(account).equivalent(&array(person)));
}

#[test]
fn graph_path_supertypes_union_both_element_kinds_and_admit_nulls() {
    let path = |node, edge_table, edge_property| {
        let Type::GraphElement(node) = node else {
            panic!()
        };
        Type::GraphPath(
            crate::types::GraphPathType::new(
                node,
                crate::types::GraphElementType::new_with_element_tables(
                    ["g"],
                    crate::types::GraphElementKind::Edge,
                    [edge_table],
                    vec![crate::types::GraphPropertyType::new(
                        edge_property,
                        Type::Int64,
                    )],
                )
                .into(),
            )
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
        union_path.edge_type().element_table_names(),
        ["Owns", "Transfers"]
    );
    assert_eq!(union_path.edge_type().property_types().len(), 2);
    assert!(coerces_implicitly(&left, &union));
    assert!(coerces_implicitly(&right, &union));
    assert!(!coerces_implicitly(&union, &left));
    let mut args = ArgSet::default();
    args.insert(Arg::Untyped(Untyped::Null), false);
    args.insert(Arg::Typed(Operand::plain(&union)), false);
    assert_eq!(unify_set(&args), Some(union.clone()));
    args.insert(Arg::Untyped(Untyped::EmptyArray), false);
    assert_eq!(unify_set(&args), None);
}

#[test]
fn struct_equality_folds_ascii_names_while_equivalence_ignores_them() {
    let named = structure(vec![(Some("Key"), Type::Int64), (None, Type::String)]);
    let folded = structure(vec![(Some("kEY"), Type::Int64), (Some(""), Type::String)]);
    let renamed = structure(vec![(Some("other"), Type::Int64), (None, Type::String)]);

    assert!(named.equals(&folded));
    assert!(!named.equals(&renamed));
    assert!(named.equivalent(&renamed));
    assert!(
        structure(vec![(Some("ÅA"), Type::Int64)])
            .equals(&structure(vec![(Some("Åa"), Type::Int64)]))
    );
    assert!(
        !structure(vec![(Some("Åa"), Type::Int64)])
            .equals(&structure(vec![(Some("åa"), Type::Int64)]))
    );
    assert!(!named.equivalent(&structure(vec![
        (None, Type::String),
        (Some("Key"), Type::Int64)
    ])));
}

#[test]
fn a_parameter_is_a_literal_only_on_the_second_pass() {
    fn param(ty: &Type) -> Operand<'_> {
        Operand {
            ty,
            source: ValueSource::Parameter,
            fields: Fields::FromType,
        }
    }
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Date), param(&Type::String)]),
        Some(Type::Date)
    );
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Date), Operand::plain(&Type::String)]),
        None
    );
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Numeric), param(&Type::Float64)]),
        Some(Type::Float64)
    );
}

#[test]
fn a_struct_coercion_of_unequal_arity_is_rejected_rather_than_truncated() {
    let utc = crate::TimeZone::utc();
    let env = crate::analyzer::value::FoldEnv::new(&utc, None, None, None);
    let fields_of = |count: usize, ty: &Type| {
        Type::Struct(Arc::new(
            (0..count)
                .map(|i| StructField {
                    name: Some(format!("f{i}")),
                    ty: ty.clone(),
                })
                .collect(),
        ))
    };
    let make_struct = |count: usize| r::Expr::MakeStruct {
        fields: (0..count)
            .map(|_| {
                r::Expr::cast(
                    r::Expr::literal(r::Value::Int64(1), Type::Int64),
                    Type::Int64,
                )
            })
            .collect(),
        ty: fields_of(count, &Type::Int64),
    };
    for (from, to) in [(2, 3), (3, 2)] {
        assert!(
            add_cast_or_convert_literal(make_struct(from), &fields_of(to, &Type::Int64), env, None)
                .is_err(),
            "a {from}-field MakeStruct zipped against a {to}-field target once produced a \
             tree whose type claimed {to} fields; BigQuery rejects both directions with \
             `No matching signature`, dry run 2026-08-03",
        );
    }
    for arity in [2usize, 3] {
        let target = fields_of(arity, &Type::Float64);
        let coerced = add_cast_or_convert_literal(make_struct(arity), &target, env, None)
            .expect("an equal-arity struct coercion still runs field by field");
        assert!(
            matches!(&coerced, r::Expr::MakeStruct { fields, ty }
                if fields.len() == arity && ty.equals(&target)),
            "the arity is what the rejections above turn on: at {arity} fields each the same \
             arm still casts every field and takes the target's type, so a blanket rejection \
             of MakeStruct would fail here rather than pass those",
        );
    }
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
