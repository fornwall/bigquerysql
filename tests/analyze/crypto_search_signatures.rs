use bigquerysql::{SimpleCatalog, Type, resolved as r, types::StructField};
use std::sync::Arc;

fn output_types(sql: &str) -> Vec<Type> {
    let statement = super::analyzed_against(&SimpleCatalog::new(), sql);
    let r::Statement::Query(query) = statement else {
        panic!("expected a query");
    };
    query
        .output_columns
        .into_iter()
        .map(|column| column.column.ty.clone())
        .collect()
}

#[test]
fn key_chain_results_keep_the_fields_consumed_by_encryption_overloads() {
    assert_eq!(
        output_types("SELECT KEYS.KEYSET_CHAIN('x', b'x'), DLP_KEY_CHAIN('x', b'x')"),
        [
            Type::Struct(
                vec![
                    StructField::named("kms_resource_name", Type::String),
                    StructField::named("first_level_keyset", Type::Bytes),
                    StructField::named("second_level_keyset", Type::Bytes),
                ]
                .into()
            ),
            Type::Struct(
                vec![
                    StructField::named("kms_resource_name", Type::String),
                    StructField::named("wrapped_key", Type::Bytes),
                ]
                .into()
            ),
        ]
    );
    assert_eq!(
        output_types(
            "SELECT AEAD.DECRYPT_STRING(KEYS.KEYSET_CHAIN('x', b'x'), b'x', ''), DLP_DETERMINISTIC_ENCRYPT(DLP_KEY_CHAIN('x', b'x'), 'x', '')"
        ),
        [Type::String, Type::String]
    );
}

#[test]
fn text_statistics_expose_different_structured_array_elements() {
    assert_eq!(
        output_types("SELECT BAG_OF_WORDS(['a']), TF_IDF(['a']) OVER() FROM UNNEST([1])"),
        [
            Type::Array(Arc::new(Type::Struct(
                vec![
                    StructField::named("term", Type::String),
                    StructField::named("count", Type::Int64),
                ]
                .into()
            ))),
            Type::Array(Arc::new(Type::Struct(
                vec![
                    StructField::named("index", Type::String),
                    StructField::named("value", Type::Float64),
                ]
                .into()
            ))),
        ]
    );
}

#[test]
fn array_prefix_preserves_the_input_element_type() {
    assert_eq!(
        output_types(
            "SELECT ARRAY_FIRST_N([STRUCT('x' AS label)], 1), ARRAY_FIRST_N([DATE '2026-09-16'], 1)"
        ),
        [
            Type::Array(Arc::new(Type::Struct(
                vec![StructField::named("label", Type::String)].into()
            ))),
            Type::Array(Arc::new(Type::Date)),
        ]
    );
}

#[test]
fn optional_search_arguments_bind_in_registry_order() {
    assert_eq!(
        output_types(
            "SELECT SEARCH(JSON '{\"x\":\"a\"}', 'a', analyzer_options => '{}', analyzer => 'LOG_ANALYZER', json_scope => 'JSON_VALUES'), TEXT_ANALYZE('a', analyzer_options => '{}', analyzer => 'LOG_ANALYZER')"
        ),
        [Type::Bool, Type::Array(Arc::new(Type::String))]
    );
}
