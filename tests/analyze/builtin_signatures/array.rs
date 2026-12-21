use super::{catalog, output_types};

#[test]
fn array_is_distinct_reads_a_typed_null_as_its_type() {
    for (typed_null, written) in [
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            "SELECT ARRAY_IS_DISTINCT(ARRAY<FLOAT64>[])",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS INT64))",
            "SELECT ARRAY_IS_DISTINCT(1)",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<STRUCT<x INT64>>))",
            "SELECT ARRAY_IS_DISTINCT([STRUCT(1 AS x)])",
        ),
    ] {
        let rejection = |sql| crate::rejected_against(&catalog(), sql).to_string();
        assert_eq!(rejection(typed_null), rejection(written));
    }
}

#[test]
fn array_first_n_returns_its_input_array_type() {
    assert_eq!(
        output_types(
            "SELECT ARRAY_FIRST_N([STRUCT('x' AS label)], 1), \
             ARRAY_FIRST_N([DATE '2026-09-16'], 1)"
        ),
        ["ARRAY<STRUCT<label STRING>>", "ARRAY<DATE>"]
    );
}
