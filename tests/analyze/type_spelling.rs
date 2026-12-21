use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};
use std::sync::Arc;

// `t` has one column so that `INSERT ROW` matches a one-column source.

pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
        .with_table(SimpleTable::new(
            "structured",
            vec![Column::new(
                "s",
                Type::Struct(
                    ["a b", "b", "c", "d"]
                        .into_iter()
                        .map(|name| StructField::named(name, Type::Int64))
                        .collect::<Vec<_>>()
                        .into(),
                ),
            )],
        ))
        .with_table(SimpleTable::new(
            "measured",
            vec![Column::new("v", Type::Float64)],
        ))
}

#[test]
fn type_name_spells_every_field_where_short_type_name_elides() {
    let four = Type::Struct(
        ["a", "b", "c", "d"]
            .into_iter()
            .map(|name| StructField::named(name, Type::Int64))
            .collect::<Vec<_>>()
            .into(),
    );
    assert_eq!(
        four.type_name(),
        "STRUCT<a INT64, b INT64, c INT64, d INT64>",
    );
    assert_eq!(
        Type::Array(Arc::new(four)).type_name(),
        "ARRAY<STRUCT<a INT64, b INT64, c INT64, d INT64>>",
    );
    assert_eq!(
        Type::Struct(vec![StructField::named("a b", Type::Float64)].into()).type_name(),
        "STRUCT<`a b` FLOAT64>",
    );
    assert_eq!(
        Type::Struct(vec![StructField::unnamed(Type::Int64)].into()).type_name(),
        "STRUCT<INT64>",
    );
}

#[test]
fn display_is_the_type_name() {
    let fields = Type::Struct(
        vec![
            StructField::named("select", Type::Int64),
            StructField::named("plain", Type::String),
            StructField::unnamed(Type::Float64),
        ]
        .into(),
    );
    for ty in [
        Type::Int64,
        Type::Float64,
        Type::Range(Arc::new(Type::Date)),
        Type::Array(Arc::new(fields.clone())),
        fields.clone(),
    ] {
        assert_eq!(ty.to_string(), ty.type_name());
    }
    // INFORMATION_SCHEMA.ROUTINES.data_type keeps the backticks of a reserved-word field name.
    assert_eq!(
        fields.to_string(),
        "STRUCT<`select` INT64, plain STRING, FLOAT64>",
    );
}

#[test]
fn struct_type_name_quotes_fields_around_rendered_types() {
    assert_eq!(
        bigquerysql::types::struct_type_name([
            (Some("select"), "INT64 NOT NULL".to_string()),
            (Some("plain"), "STRING(5)".to_string()),
            (None, "FLOAT64".to_string()),
        ]),
        "STRUCT<`select` INT64 NOT NULL, plain STRING(5), FLOAT64>",
    );
}
