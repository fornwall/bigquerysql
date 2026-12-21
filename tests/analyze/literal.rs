use super::{assert_outcomes_against, resolved};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn float_literal_resolves_to_float64() {
    for (sql, value) in [
        ("SELECT 1.5 AS f", "Float64(1.5)"),
        ("SELECT 1. AS f", "Float64(1.0)"),
        ("SELECT .5 AS f", "Float64(0.5)"),
        ("SELECT 1.5e3 AS f", "Float64(1500.0)"),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("f := $query.f#1 [FLOAT64]")
                && dump.contains(&format!("Literal({value}) [FLOAT64]")),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn a_float_literal_reaching_a_decimal_reparses_its_written_image() {
    let colliding = resolved(
        "SELECT [CAST(1 AS BIGNUMERIC), 1.1, \
         1.1000000000000000888178419700125232338905334472656250]",
    );
    assert!(
        colliding.contains("Decimal(\"1.1\")")
            && colliding.contains("Decimal(\"1.10000000000000008881784197001252323389\")"),
        "{colliding}"
    );
}

#[test]
fn a_float64_literal_to_a_catalog_float32_is_unsupported() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "floats",
        vec![Column::new("f", Type::Float32)],
    ));
    let refusal = "unsupported: coercing a FLOAT64 literal to FLOAT32 (FLOAT32 is not a \
                   BigQuery type; only a catalog column can have it)";
    assert_outcomes_against(
        &catalog,
        &[
            ("SELECT f = 1.5 FROM floats", refusal),
            ("INSERT INTO floats VALUES (1.5)", refusal),
            ("UPDATE floats SET f = 1.5 WHERE true", refusal),
            ("SELECT IF(true, f, 1.5) FROM floats", refusal),
            ("SELECT [f, 1.5] FROM floats", refusal),
            ("SELECT f FROM floats UNION ALL SELECT 1.5", refusal),
        ],
    );
}

#[test]
fn struct_supertype_is_fieldwise_and_keeps_only_dominant_names() {
    let nested = resolved("SELECT [STRUCT(NULL AS x), STRUCT(STRUCT(1 AS leaked) AS x)]");
    assert!(nested.contains("[ARRAY<STRUCT<x STRUCT<INT64>>>]"));
    assert!(!nested.contains("leaked"));
}
