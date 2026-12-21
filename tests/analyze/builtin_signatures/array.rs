use super::output_types;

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
