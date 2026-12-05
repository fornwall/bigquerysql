use super::cast::cast_allowed;
use super::coercion::kind_cost;
use super::properties::{KeyUse, no_key_type};
use super::supertype::{
    Arg, ArgSet, admits_by_value, common_struct_supertype, specificity, unify_set,
};
use super::*;
use crate::error::Result;
use crate::resolved as r;
use crate::types::StructField;
use std::sync::Arc;

#[test]
fn shared_type_property_queries_visit_each_composite_once() {
    use crate::types::sharing_tests::{dag, measured};

    for depth in [4, 8, 16, 32] {
        let ty = dag(depth, Type::Int64);
        for property in [supports_equality, supports_grouping] {
            let (supported, visits) = measured(|| property(&ty));
            assert!(supported);
            assert_eq!(visits, depth + 2);
        }
        let (culprit, visits) = measured(|| no_key_type(&ty, KeyUse::Partitioning));
        assert!(culprit.is_none());
        assert_eq!(visits, depth + 2);
    }
}

#[test]
fn shared_property_search_preserves_boundaries_and_first_culprit() {
    use crate::types::sharing_tests::dag;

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
    use crate::types::sharing_tests::{dag, measured};

    for depth in [4, 8, 16, 32] {
        let from = dag(depth, Type::Int64);
        let target = dag(depth, Type::Float64);
        for conversion in [super::cast::explicit_cast_allowed, type_is_assignable] {
            let (allowed, visits) = measured(|| conversion(&from, &target));
            assert!(allowed);
            assert!(visits <= 8 * depth + 10, "{visits} visits at depth {depth}");
        }
        let incompatible = structure(vec![(None, target), (None, Type::Json)]);
        let source = structure(vec![(None, from), (None, Type::Int64)]);
        assert!(!type_is_assignable(&source, &incompatible));
        assert!(!super::cast::explicit_cast_allowed(&source, &incompatible));
    }
}

#[test]
fn shared_struct_supertype_construction_preserves_output_sharing() {
    use crate::types::sharing_tests::{dag, measured};

    for depth in [4, 8, 16, 32] {
        let from = dag(depth, Type::Int64);
        let to = dag(depth, Type::Float64);
        let (result, visits) = measured(|| common_supertype(&from, &to).unwrap().unwrap());
        assert!(
            visits <= 8 * (depth + 1) * (depth + 1),
            "{visits} visits at depth {depth}"
        );
        assert!(result.eq(&to));
        let mut ty = &result;
        for _ in 0..depth - 1 {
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
        fields: vec![lit(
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
    assert!(!implicitly_coerces_to(&expression, &target).unwrap());
    let operands = [Operand::plain(&target), Operand::of(&expression)];
    assert!(unify_types(&operands).unwrap().is_none());
}

#[test]
fn untyped_dominant_fields_strip_shared_aliases_without_expanding_the_type() {
    use crate::types::sharing_tests::{dag, measured};

    for depth in [4, 8, 16] {
        let dominant = r::Expr::MakeStruct {
            fields: vec![lit(r::Value::Null, Type::Int64)],
            ty: structure(vec![(Some("outer"), Type::Int64)]),
        };
        let other = structure(vec![(Some("other"), dag(depth, Type::Int64))]);
        let (result, visits) = measured(|| {
            unify_types(&[Operand::of(&dominant), Operand::plain(&other)])
                .unwrap()
                .unwrap()
        });
        assert!(
            visits <= 8 * (depth + 1) * (depth + 1),
            "{visits} visits at depth {depth}"
        );
        let Type::Struct(fields) = &result else {
            unreachable!()
        };
        assert_eq!(fields[0].name.as_deref(), Some("outer"));
        let mut ty = &fields[0].ty;
        for _ in 0..depth {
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
}

fn scalar_types() -> [Type; 20] {
    [
        Type::Int32,
        Type::Int64,
        Type::Uint32,
        Type::Uint64,
        Type::Bool,
        Type::Float32,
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
        Type::Uuid,
    ]
}

fn operand(ty: &Type, literal: bool) -> Operand<'_> {
    Operand {
        ty,
        literal,
        parameter: false,
        fields: Fields::FromType,
    }
}

fn unify_types(operands: &[Operand<'_>]) -> Result<Option<Type>> {
    let mut set = ArgSet::default();
    for operand in operands {
        set.insert(Arg::Typed(*operand), false);
    }
    unify_set(&set)
}

fn supertype(types: &[Type]) -> Result<Option<Type>> {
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
fn graph_element_supertypes_union_properties_and_table_provenance() {
    let person = graph_element(
        "g",
        "Person",
        &[("id", Type::Int64), ("name", Type::String)],
    );
    let account = graph_element(
        "G",
        "Account",
        &[("ID", Type::Int64), ("balance", Type::Int64)],
    );
    let expected = Type::GraphElement(
        crate::types::GraphElementType::new_with_element_tables(
            ["g"],
            crate::types::GraphElementKind::Node,
            ["Person", "Account"],
            vec![
                crate::types::GraphPropertyType::new("id", Type::Int64),
                crate::types::GraphPropertyType::new("name", Type::String),
                crate::types::GraphPropertyType::new("balance", Type::Int64),
            ],
        )
        .into(),
    );
    assert_eq!(
        common_supertype(&person, &account).unwrap(),
        Some(expected.clone())
    );
    assert_eq!(
        supertype(&[person.clone(), account.clone()]).unwrap(),
        Some(expected.clone())
    );
    assert!(coerces_implicitly(&person, &expected));
    assert!(coerces_implicitly(&account, &expected));
    assert!(!coerces_implicitly(&expected, &person));
    assert!(!coerces_implicitly(&person, &account));
}

#[test]
fn graph_supertypes_preserve_provenance_for_semantically_equal_elements_and_containers() {
    let person = graph_element("g", "Person", &[("id", Type::Int64)]);
    let account = graph_element("g", "Account", &[("id", Type::Int64)]);
    assert_ne!(person, account);
    assert!(person.equals(&account));
    assert!(person.equivalent(&account));
    let union = common_supertype(&person, &account).unwrap().unwrap();
    let Type::GraphElement(element) = &union else {
        panic!()
    };
    assert_eq!(element.element_table_names(), ["Account", "Person"]);
    assert_eq!(
        common_supertype(&array(person.clone()), &array(account.clone())).unwrap(),
        Some(array(union.clone()))
    );
    assert_eq!(
        supertype(&[struct_of(person), struct_of(account)]).unwrap(),
        Some(struct_of(union))
    );
}

#[test]
fn graph_supertypes_refuse_other_graphs_kinds_and_inconsistent_property_types() {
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
        assert_eq!(common_supertype(&node, &incompatible).unwrap(), None);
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
        supertype(&[array(person.clone()), array(account.clone())]).unwrap(),
        None
    );
    assert!(!array_coerces_implicitly(&array(account), &array(person)));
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
    let union = common_supertype(&left, &right).unwrap().unwrap();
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
    args.insert(Arg::UntypedNull, false);
    args.insert(Arg::Typed(Operand::plain(&union)), false);
    assert_eq!(unify_set(&args).unwrap(), Some(union.clone()));
    args.insert(Arg::UntypedEmptyArray, false);
    assert_eq!(unify_set(&args).unwrap(), None);
}

#[test]
fn graph_element_casts_keep_the_source_columns_table_provenance() {
    let source = graph_element("g", "Person", &[("id", Type::Int64)]);
    let other = graph_element("g", "Account", &[("balance", Type::Int64)]);
    let target = common_supertype(&source, &other).unwrap().unwrap();
    let expr = r::Expr::ColumnRef {
        column: r::ResolvedColumn::new(1, "t", "n", source.clone()),
        is_correlated: true,
    };
    let utc = crate::TimeZone::utc();
    let env = crate::analyzer::value::FoldEnv::new(&utc, None, None, None);
    let cast = add_cast_or_convert_literal(expr.clone(), &target, env, None).unwrap();
    let r::Expr::Cast {
        expr: input, ty, ..
    } = cast
    else {
        panic!()
    };
    assert_eq!(*input, expr);
    assert_eq!(ty, target);
    assert_eq!(input.ty(), &source);
}

#[test]
fn ordering_is_upstreams_predicate_and_not_a_two_arm_match() {
    for ty in [
        Type::Int64,
        Type::Float64,
        Type::String,
        Type::Bytes,
        Type::Bool,
        Type::Date,
        Type::Timestamp,
        Type::Time,
        Type::Datetime,
        Type::Numeric,
        Type::BigNumeric,
        Type::Interval,
        Type::Uuid,
        range(Type::Date),
    ] {
        assert!(supports_ordering(&ty), "{ty}");
    }
    for ty in [
        Type::Geography,
        struct_of(Type::Int64),
        Type::Json,
        array(Type::Int64),
    ] {
        assert!(!supports_ordering(&ty), "{ty}");
    }
}

#[test]
fn equality_is_not_ordering_and_a_struct_is_where_they_part() {
    assert!(supports_equality(&struct_of(Type::Int64)));
    assert!(!supports_ordering(&struct_of(Type::Int64)));
    for ty in [Type::Int64, Type::Bytes, Type::Date, Type::Interval] {
        assert!(supports_equality(&ty), "{ty}");
    }
    for ty in [
        Type::Geography,
        Type::Json,
        array(Type::Int64),
        struct_of(array(Type::Int64)),
        struct_of(Type::Geography),
        struct_of(Type::Json),
    ] {
        assert!(!supports_equality(&ty), "{ty}");
    }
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
fn grouping_and_partitioning_differ_only_on_floating_point_types() {
    for ty in [
        Type::Int32,
        Type::Int64,
        Type::Uint32,
        Type::Uint64,
        Type::Bool,
        Type::String,
        Type::Bytes,
        Type::Date,
        Type::DatePart,
        Type::Timestamp,
        Type::Time,
        Type::Datetime,
        Type::Numeric,
        Type::BigNumeric,
        Type::Interval,
        range(Type::Date),
        Type::Uuid,
        array(Type::Int64),
        struct_of(Type::Int64),
    ] {
        assert_eq!(ungroupable_description(&ty), None, "{ty}");
        assert_eq!(unpartitionable_description(&ty), None, "{ty}");
    }

    for (ty, description) in [
        (Type::Geography, "GEOGRAPHY"),
        (Type::Json, "JSON"),
        (struct_of(Type::Geography), "STRUCT containing GEOGRAPHY"),
        (array(Type::Json), "ARRAY containing JSON"),
    ] {
        assert_eq!(
            ungroupable_description(&ty),
            Some(description.to_string()),
            "{ty}"
        );
        assert_eq!(
            unpartitionable_description(&ty),
            ungroupable_description(&ty),
            "{ty}"
        );
    }

    for ty in [Type::Float32, Type::Float64] {
        assert_eq!(ungroupable_description(&ty), None, "{ty}");
        assert_eq!(
            unpartitionable_description(&ty),
            Some(ty.external_name().to_string()),
            "{ty}"
        );
        assert!(
            std::ptr::eq(no_key_type(&ty, KeyUse::Partitioning).unwrap(), &ty),
            "the culprit reference is the type itself, which is how the description \
             distinguishes it from a type that merely contains one"
        );
    }

    assert_eq!(ungroupable_description(&struct_of(Type::Float64)), None);
    assert_eq!(
        unpartitionable_description(&struct_of(Type::Float64)),
        Some("STRUCT containing FLOAT64".to_string())
    );
    assert_eq!(
        unpartitionable_description(&array(Type::Float32)),
        Some("ARRAY containing FLOAT32".to_string())
    );
}

#[test]
fn implicit_coercion_is_transitive_over_the_scalar_domain() {
    let types = scalar_types();
    for from in &types {
        for via in &types {
            if !coerces_implicitly(from, via) {
                continue;
            }
            for to in &types {
                if coerces_implicitly(via, to) {
                    assert!(
                        coerces_implicitly(from, to),
                        "{from} coerces to {via} and {via} coerces to {to}, but {from} \
                         does not coerce to {to}"
                    );
                }
            }
        }
    }
}

#[test]
fn assignment_coercion_adds_exactly_two_narrowing_edges() {
    let types = scalar_types();
    for from in &types {
        for to in &types {
            let added = matches!(
                (from, to),
                (Type::Int64, Type::Int32) | (Type::Uint64, Type::Uint32)
            );
            assert_eq!(
                type_is_assignable(from, to),
                coerces_implicitly(from, to) || added,
                "{from} to {to}"
            );
        }
    }
}

#[test]
fn a_struct_field_is_assignable_by_implicit_coercion_alone() {
    let types = scalar_types();
    for from in &types {
        for to in &types {
            assert_eq!(
                type_is_assignable(&struct_of(from.clone()), &struct_of(to.clone())),
                coerces_implicitly(from, to),
                "STRUCT<a {from}> to STRUCT<a {to}>: a field takes neither narrowing edge, and a \
                 FLOAT64 field reaches FLOAT32 by no literal coercion"
            );
        }
    }
}

#[test]
fn type_ordering_keys_are_injective_over_the_scalar_domain() {
    let types = scalar_types();
    for (index, left) in types.iter().enumerate() {
        for right in &types[index + 1..] {
            assert_ne!(
                specificity(left),
                specificity(right),
                "{left} and {right} share specificity {}",
                specificity(left)
            );
            assert_ne!(
                kind_cost(left),
                kind_cost(right),
                "{left} and {right} share coercion cost key {}",
                kind_cost(left)
            );
        }
    }
}

#[test]
fn scalar_supertypes_are_reachable_from_every_operand() {
    let types = scalar_types();
    for left in &types {
        for right in &types {
            for left_literal in [false, true] {
                for right_literal in [false, true] {
                    let operands = [operand(left, left_literal), operand(right, right_literal)];
                    let Ok(Some(target)) = unify_types(&operands) else {
                        continue;
                    };
                    assert!(
                        types.contains(&target),
                        "{left} and {right} produced non-scalar supertype {target}"
                    );
                    for source in operands {
                        let reaches = if source.literal {
                            admits_by_value(source, &target)
                        } else {
                            coerces_implicitly(source.ty, &target)
                        };
                        assert!(
                            reaches,
                            "{}{} cannot reach computed supertype {target}",
                            source.ty,
                            if source.literal { " literal" } else { "" }
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn scalar_type_unification_is_order_independent() {
    let types = scalar_types();
    for left in &types {
        for right in &types {
            for left_literal in [false, true] {
                for right_literal in [false, true] {
                    let forward =
                        unify_types(&[operand(left, left_literal), operand(right, right_literal)]);
                    let reverse =
                        unify_types(&[operand(right, right_literal), operand(left, left_literal)]);
                    assert_eq!(
                        forward.as_ref().ok(),
                        reverse.as_ref().ok(),
                        "unifying {}{} with {}{} depends on operand order: \
                         {forward:?} versus {reverse:?}",
                        left,
                        if left_literal { " literal" } else { "" },
                        right,
                        if right_literal { " literal" } else { "" },
                    );
                }
            }
        }
    }
}

#[test]
fn the_numeric_lattice_is_upstreams_and_not_a_chain() {
    #[rustfmt::skip]
    let cases = [
        (vec![Type::Int64, Type::Numeric], Some(Type::Numeric)),
        (vec![Type::Numeric, Type::BigNumeric], Some(Type::BigNumeric)),
        (vec![Type::BigNumeric, Type::Float64], Some(Type::Float64)),
        (vec![Type::Int32, Type::Int64], Some(Type::Int64)),
        (vec![Type::Uint32, Type::Int64], Some(Type::Int64)),
        (vec![Type::Uint32, Type::Uint64], Some(Type::Uint64)),
        (vec![Type::Float32, Type::Float64], Some(Type::Float64)),
        (vec![Type::Float32, Type::Numeric], Some(Type::Float64)),
        (vec![Type::Int64, Type::Uint64], None),
        (vec![Type::Int32, Type::Uint64], None),
        (vec![Type::Int64, Type::Uint64, Type::Float64], Some(Type::Float64)),
        (vec![Type::Int64, Type::Uint64, Type::Numeric], Some(Type::Numeric)),
    ];
    for (types, want) in cases {
        assert_eq!(supertype(&types).unwrap(), want, "{types:?}");
    }
}

#[test]
fn the_only_temporal_coercion_is_date_to_datetime() {
    for (types, want) in [
        (vec![Type::Date, Type::Datetime], Some(Type::Datetime)),
        (vec![Type::Date, Type::Timestamp], None),
        (vec![Type::Datetime, Type::Timestamp], None),
        (vec![Type::Date, Type::Time], None),
        (vec![Type::Int64, Type::Date], None),
    ] {
        assert_eq!(supertype(&types).unwrap(), want, "{types:?}");
    }
}

#[test]
fn a_literal_is_held_out_of_the_candidate_set_and_tested_against_it() {
    for (plain, literal, want) in [
        (Type::Numeric, Type::Float64, Type::Numeric),
        (Type::BigNumeric, Type::Float64, Type::BigNumeric),
        (Type::Int32, Type::Int64, Type::Int32),
        (Type::Uint32, Type::Int64, Type::Uint32),
        (Type::Uint64, Type::Int64, Type::Uint64),
    ] {
        assert_eq!(
            unify_types(&[Operand::plain(&plain), operand(&literal, true)]).unwrap(),
            Some(want),
            "{plain} with a {literal} literal"
        );
    }
    for (left, right, want) in [
        (Type::Numeric, Type::Float64, Type::Float64),
        (Type::Int32, Type::Int64, Type::Int64),
    ] {
        assert_eq!(
            unify_types(&[Operand::plain(&left), Operand::plain(&right)]).unwrap(),
            Some(want),
            "{left} with {right}"
        );
    }
    assert_eq!(
        unify_types(&[
            Operand::plain(&Type::Numeric),
            Operand::of(&explicit_lit(r::Value::Float64(1.5), Type::Float64))
        ])
        .unwrap(),
        Some(Type::Float64)
    );
    assert_eq!(
        unify_types(&[
            Operand::plain(&Type::Numeric),
            Operand::of(&lit(r::Value::Float64(1.5), Type::Float64))
        ])
        .unwrap(),
        Some(Type::Numeric)
    );
}

#[test]
fn a_parameter_is_a_literal_only_on_the_second_pass() {
    fn param(ty: &Type) -> Operand<'_> {
        Operand {
            ty,
            literal: false,
            parameter: true,
            fields: Fields::FromType,
        }
    }
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Date), param(&Type::String)]).unwrap(),
        Some(Type::Date)
    );
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Date), Operand::plain(&Type::String)]).unwrap(),
        None
    );
    assert_eq!(
        unify_types(&[Operand::plain(&Type::Int32), param(&Type::Int64)]).unwrap(),
        Some(Type::Int64)
    );
}

#[test]
fn the_isolated_kinds_unify_only_with_themselves() {
    for ty in [
        Type::Bool,
        Type::String,
        Type::Bytes,
        Type::Timestamp,
        Type::Time,
        Type::Interval,
        Type::Geography,
        Type::Json,
        Type::Uuid,
    ] {
        assert_eq!(
            common_supertype(&ty, &ty).unwrap(),
            Some(ty.clone()),
            "{ty} with itself"
        );
        assert_eq!(
            common_supertype(&ty, &Type::Int64).unwrap(),
            None,
            "{ty} with INT64"
        );
    }
    assert_eq!(
        common_supertype(&range(Type::Date), &range(Type::Date)).unwrap(),
        Some(range(Type::Date))
    );
    assert_eq!(
        common_supertype(&range(Type::Date), &range(Type::Datetime)).unwrap(),
        None
    );
}

#[test]
fn arrays_of_different_element_types_have_no_supertype() {
    assert_eq!(
        common_supertype(&array(Type::Int64), &array(Type::String)).unwrap(),
        None,
        "BigQuery does not enable FEATURE_CAST_DIFFERENT_ARRAY_TYPES, so unequal element \
         types unify to nothing rather than element-wise"
    );
}

#[test]
fn struct_supertyping_is_field_wise_and_named_by_the_dominant_argument() {
    let one = |name, ty| structure(vec![(Some(name), ty)]);

    let int_lower = one("a", Type::Int64);
    #[rustfmt::skip]
    let cases = [
        (int_lower.clone(), one("A", Type::Int64), Some(int_lower.clone())),
        (int_lower.clone(), one("a", Type::String), None),
        (int_lower.clone(), one("b", Type::Float64), Some(one("a", Type::Float64))),
        (one("b", Type::Float64), int_lower.clone(), Some(one("b", Type::Float64))),
        (int_lower.clone(), structure(vec![(Some("a"), Type::Int64), (Some("b"), Type::Int64)]), None),
        (int_lower, Type::Int64, None),
    ];
    for (left, right, want) in cases {
        assert_eq!(
            common_supertype(&left, &right).unwrap(),
            want,
            "{left} with {right}"
        );
    }

    let signed = one("k", Type::Int64);
    let unsigned = one("k", Type::Uint64);
    let double_literal = one("k", Type::Float64);
    let mut set = ArgSet::default();
    set.insert(Arg::Typed(Operand::plain(&signed)), false);
    set.insert(Arg::Typed(Operand::plain(&unsigned)), false);
    set.insert(Arg::Typed(operand(&double_literal, true)), false);
    assert_eq!(
        common_struct_supertype(&set).unwrap(),
        Some(one("k", Type::Float64))
    );
    assert_eq!(common_supertype(&signed, &unsigned).unwrap(), None);
}

#[test]
fn the_cast_matrix_is_the_map_and_not_a_rule_of_thumb() {
    for (from, to, allowed) in [
        (Type::Bool, Type::Int32, true),
        (Type::Bool, Type::Uint64, true),
        (Type::Bool, Type::Float64, false),
        (Type::Bool, Type::Numeric, false),
        (Type::Float64, Type::Bool, false),
        (Type::Time, Type::String, true),
        (Type::Date, Type::Time, false),
        (Type::Time, Type::Date, false),
        (Type::Timestamp, Type::Time, true),
        (Type::Datetime, Type::Time, true),
        (Type::Interval, Type::String, true),
        (Type::String, Type::Interval, true),
        (Type::Interval, Type::Int64, false),
        (Type::Geography, Type::String, false),
        (Type::String, Type::Geography, false),
        (Type::Json, Type::String, false),
        (Type::Numeric, Type::Json, false),
        (Type::BigNumeric, Type::Json, false),
        (Type::Int64, Type::Json, false),
        (Type::Uuid, Type::Bytes, true),
        (Type::Bytes, Type::Uuid, true),
        (Type::Uuid, Type::Int64, false),
        (range(Type::Date), Type::String, true),
        (Type::String, range(Type::Date), true),
        (range(Type::Date), Type::Date, false),
    ] {
        assert_eq!(cast_allowed(&from, &to), allowed, "{from} to {to}");
    }
}

#[test]
fn an_error_call_is_never_a_make_struct_so_the_retype_may_run_before_the_struct_arm() {
    let make_struct = r::Expr::MakeStruct {
        fields: vec![lit(r::Value::Int64(1), Type::Int64)],
        ty: structure(vec![(None, Type::Int64)]),
    };
    assert!(
        !is_error_call(&make_struct),
        "add_cast_or_convert_literal retypes an ERROR() call before it reaches the STRUCT \
         arm, which is only order-independent because is_error_call reads a FunctionCall and \
         a MakeStruct is a different variant",
    );
}

#[test]
fn a_struct_coercion_of_unequal_arity_is_refused_rather_than_truncated() {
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
            .map(|_| r::Expr::cast(lit(r::Value::Int64(1), Type::Int64), Type::Int64))
            .collect(),
        ty: fields_of(count, &Type::Int64),
    };
    for (from, to) in [(2, 3), (3, 2)] {
        assert!(
            add_cast_or_convert_literal(make_struct(from), &fields_of(to, &Type::Int64), env, None)
                .is_err(),
            "a {from}-field MakeStruct zipped against a {to}-field target once produced a \
             tree whose type claimed {to} fields; the service rejects both directions with \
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
            "the arity is what the refusals above turn on: at {arity} fields each the same \
             arm still casts every field and takes the target's type, so a blanket refusal \
             of MakeStruct would fail here rather than pass those",
        );
    }
}

#[test]
fn implicit_literal_conversion_does_not_admit_an_explicit_only_cast() {
    let integer = lit(r::Value::Int64(1), Type::Int64);
    let utc = crate::TimeZone::utc();
    let env = crate::analyzer::value::FoldEnv::new(&utc, None, None, None);
    assert!(add_cast_or_convert_literal(integer, &Type::String, env, None).is_err());
}
