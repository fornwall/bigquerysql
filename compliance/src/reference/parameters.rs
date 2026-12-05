use std::collections::BTreeSet;

use super::array;
use crate::feature::LanguageFeature;
use bigquerysql::{QueryParameters, Type, types::StructField};

pub fn positional_types(written: &str) -> Option<Vec<Type>> {
    fn resolve(ty: &bigquerysql::ast::Type, sql: &str) -> Option<Type> {
        use bigquerysql::ast::TypeKind;
        if ty.parameters.is_some() || ty.collate.is_some() {
            return None;
        }
        match &ty.kind {
            TypeKind::Array(element) => return Some(array(resolve(element, sql)?)),
            TypeKind::Struct(fields) => {
                return Some(Type::Struct(
                    fields
                        .iter()
                        .map(|field| {
                            Some(StructField {
                                name: field.name.as_ref().map(|name| name.name.clone()),
                                ty: resolve(&field.ty, sql)?,
                            })
                        })
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                ));
            }
            TypeKind::Simple(path) if path.names.len() == 1 => {
                match path.names[0].name.to_ascii_lowercase().as_str() {
                    "int32" => return Some(Type::Int32),
                    "uint32" => return Some(Type::Uint32),
                    "uint64" => return Some(Type::Uint64),
                    "float" => return Some(Type::Float32),
                    "double" => return Some(Type::Float64),
                    _ => {}
                }
            }
            _ => {}
        }
        bigquerysql::analyze_type(
            bigquerysql::ParsedIn::new(ty, sql),
            &bigquerysql::SimpleCatalog::new(),
        )
        .ok()
        .map(|analyzed| analyzed.ty)
    }
    written
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|sql| resolve(&bigquerysql::parse_type(sql).ok()?, sql))
        .collect()
}

#[test]
fn positional_parameter_types_follow_the_upstream_driver_comma_split() {
    assert_eq!(
        positional_types("array<struct<x int64>>,string,,array<int32>"),
        Some(vec![
            array(Type::Struct(
                vec![StructField::named("x", Type::Int64)].into()
            )),
            Type::String,
            array(Type::Int32),
        ]),
    );
    assert_eq!(
        positional_types("struct<x int64, y string>"),
        None,
        "run_analyzer_test.cc splits positional_parameter_types at every comma before AnalyzeType",
    );
    assert_eq!(positional_types("string(3)"), None);
}

pub fn declared() -> Vec<(&'static str, Type)> {
    vec![
        ("test_param_bool", Type::Bool),
        ("test_param_int32", Type::Int32),
        ("test_param_int64", Type::Int64),
        ("test_param_uint32", Type::Uint32),
        ("test_param_uint64", Type::Uint64),
        ("test_param_float", Type::Float32),
        ("test_param_double", Type::Float64),
        ("test_param_numeric", Type::Numeric),
        ("test_param_bignumeric", Type::BigNumeric),
        ("test_param_bytes", Type::Bytes),
        ("test_param_string", Type::String),
        ("test_param_timestamp", Type::Timestamp),
        ("test_param_MixEdCaSe", Type::String),
        (
            "test_param_struct",
            Type::Struct(
                vec![
                    StructField::named("a", Type::Int32),
                    StructField::named("b", Type::String),
                ]
                .into(),
            ),
        ),
        ("test_param_empty_struct", Type::Struct(vec![].into())),
        (
            "test_param_struct_two_int64",
            Type::Struct(vec![StructField::unnamed(Type::Int64); 2].into()),
        ),
        ("test_param_json", Type::Json),
        ("test_param_array", array(Type::Int32)),
        ("test_param_array_int64", array(Type::Int64)),
        ("test_param_array_float", array(Type::Float32)),
        ("test_param_array_double", array(Type::Float64)),
        ("test_param_array_string", array(Type::String)),
        (
            "test_param_array_struct_int64",
            array(Type::Struct(vec![StructField::unnamed(Type::Int64)].into())),
        ),
        ("select", Type::Bool),
        ("_p3_StrinG", Type::String),
        ("_P4_string", Type::String),
    ]
}

#[cfg(test)]
const UNMODELLED_PARAMETERS: &[(&str, &str)] = &[
    (
        "test_param_proto",
        "PROTO `googlesql_test::KitchenSinkPB` (`analyzer_test_options.cc:252-254`)",
    ),
    (
        "test_param_approx_distance_function_options_proto",
        "PROTO `googlesql_test::TestApproxDistanceFunctionOptionsProto` (`:256-259`)",
    ),
    (
        "test_param_enum",
        "ENUM `googlesql_test::TestEnum` (`:261-263`)",
    ),
    ("test_param_array_enum", "ARRAY of that ENUM (`:265-266`)"),
    (
        "test_param_vector",
        "VECTOR (`:277-278`), which run_analyzer_test.cc:726 registers only \
         where the case enables FEATURE_VECTOR_TYPE",
    ),
    (
        "test_param_array_vector",
        "ARRAY of that VECTOR (`:279-280`)",
    ),
    (
        "test_param_struct_vector",
        "STRUCT<v VECTOR, i INT64> over that VECTOR (`:281-284`)",
    ),
    (
        "proto",
        "PROTO `googlesql_test::KitchenSinkPB` again, under a reserved-keyword \
         name (`:320`)",
    ),
];

fn supported(ty: &Type, features: &BTreeSet<LanguageFeature>) -> bool {
    match ty {
        Type::Numeric => features.contains(&LanguageFeature::NumericType),
        Type::BigNumeric => features.contains(&LanguageFeature::BigNumericType),
        Type::Json => features.contains(&LanguageFeature::JsonType),
        Type::Float32 => !features.contains(&LanguageFeature::DisableFloat32),
        Type::Bool
        | Type::Int32
        | Type::Int64
        | Type::Uint32
        | Type::Uint64
        | Type::Float64
        | Type::Bytes
        | Type::String
        | Type::Timestamp => true,
        Type::Array(inner) => supported(inner, features),
        Type::Struct(fields) => fields.iter().all(|f| supported(&f.ty, features)),
        other => unreachable!("no standard query parameter has type {other:?}"),
    }
}

pub fn standard_named(features: &BTreeSet<LanguageFeature>) -> QueryParameters {
    QueryParameters::named(supported_declarations(features))
}

pub fn standard_named_allowing_undeclared(features: &BTreeSet<LanguageFeature>) -> QueryParameters {
    QueryParameters::undeclared_named(supported_declarations(features))
}

fn supported_declarations(
    features: &BTreeSet<LanguageFeature>,
) -> impl Iterator<Item = (&'static str, Type)> + use<'_> {
    declared()
        .into_iter()
        .filter(|(_, ty)| supported(ty, features))
}

#[test]
fn the_transcription_accounts_for_all_thirty_four_upstream_entries() {
    assert_eq!(declared().len(), 26);
    assert_eq!(UNMODELLED_PARAMETERS.len(), 8);
    for (name, why) in UNMODELLED_PARAMETERS {
        assert!(
            !declared().iter().any(|(n, _)| n == name),
            "{name} is both supplied and listed as unmodelled ({why})",
        );
    }
}
