use super::{assert_call_shapes, catalog, output_types};
use crate::{ACCEPTED_OUTRIGHT, assert_replies_against, assert_service_replies, message};

#[test]
fn the_array_family_binds_its_element_type() {
    assert_call_shapes(&[
        (
            "SELECT ARRAY_LENGTH(SPLIT(s)) FROM t",
            "array_length(ARRAY<STRING>) -> INT64",
        ),
        (
            "SELECT ARRAY_REVERSE(SPLIT(s)) FROM t",
            "array_reverse(ARRAY<STRING>) -> ARRAY<STRING>",
        ),
        (
            "SELECT ARRAY_FIRST(SPLIT(s)) FROM t",
            "array_first(ARRAY<STRING>) -> STRING",
        ),
        (
            "SELECT ARRAY_LAST([1, 2]) FROM t",
            "array_last(ARRAY<INT64>) -> INT64",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ARRAY_LENGTH(flag) FROM t",
                "No matching signature for function ARRAY_LENGTH\n  Argument types: BOOL\n  \
                 Signature: ARRAY_LENGTH(ARRAY<T1>)\n    \
                 Argument 1: expected array type but found BOOL",
            ),
            (
                "SELECT ARRAY_TO_STRING(flag, '-') FROM t",
                "No matching signature for function ARRAY_TO_STRING\n  \
                 Argument types: BOOL, STRING\n  \
                 Signature: ARRAY_TO_STRING(ARRAY<STRING>, STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type ARRAY<STRING>\n  \
                 Signature: ARRAY_TO_STRING(ARRAY<BYTES>, BYTES, [BYTES])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type ARRAY<BYTES>",
            ),
        ],
        message,
    );
}

#[test]
fn array_concat_spells_an_explicitly_typed_argument_without_literal() {
    assert_service_replies(&[
        (
            "SELECT ARRAY_CONCAT(CAST(NULL AS FLOAT64))",
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type \
             but was DOUBLE at [1:8]",
        ),
        (
            "SELECT ARRAY_CONCAT(CAST('1-0' AS INTERVAL))",
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type \
             but was INTERVAL at [1:8]",
        ),
        (
            "SELECT ARRAY_CONCAT(CAST(NULL AS STRUCT<x INT64>))",
            "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type \
             but was STRUCT<x INT64> at [1:8]",
        ),
    ]);
}

#[test]
fn array_concat_and_array_is_distinct_require_an_array() {
    assert_call_shapes(&[
        (
            "SELECT ARRAY_CONCAT([1], [2])",
            "array_concat(ARRAY<INT64>, ARRAY<INT64>) -> ARRAY<INT64>",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([1, 2])",
            "array_is_distinct(ARRAY<INT64>) -> BOOL",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(NULL)",
            "array_is_distinct(ARRAY<INT64>) -> BOOL",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ARRAY_CONCAT([1], 2)",
                "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type \
                 but was literal INT64",
            ),
            (
                "SELECT ARRAY_IS_DISTINCT(1)",
                "ARRAY_IS_DISTINCT cannot be used on non-array type INT64",
            ),
        ],
        message,
    );
}

#[test]
fn array_is_distinct_refuses_struct_and_ungroupable_elements() {
    assert_replies_against(
        &catalog(),
        &[
            ("SELECT ARRAY_IS_DISTINCT(['a'])", ACCEPTED_OUTRIGHT),
            ("SELECT ARRAY_IS_DISTINCT([TRUE])", ACCEPTED_OUTRIGHT),
            ("SELECT ARRAY_IS_DISTINCT([b'a'])", ACCEPTED_OUTRIGHT),
            ("SELECT ARRAY_IS_DISTINCT([NUMERIC '1'])", ACCEPTED_OUTRIGHT),
            (
                "SELECT ARRAY_IS_DISTINCT([DATE '2020-01-01'])",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT ARRAY_IS_DISTINCT([STRUCT(1 AS x)])",
                "Type ARRAY<STRUCT<x INT64>> is not supported by ARRAY_IS_DISTINCT function.",
            ),
            (
                "SELECT ARRAY_IS_DISTINCT([STRUCT(1 AS `a b`)])",
                "Type ARRAY<STRUCT<`a b` INT64>> is not supported by ARRAY_IS_DISTINCT \
                 function.",
            ),
            (
                "SELECT ARRAY_IS_DISTINCT([j]) FROM t",
                "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<JSON> because the \
                 array's element type does not support grouping",
            ),
        ],
        message,
    );
}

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
        let rejection = |sql| crate::rejected_against(&catalog(), sql).bigquery_string();
        assert_eq!(rejection(typed_null), rejection(written));
    }
    assert_call_shapes(&[
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INT64>))",
            "array_is_distinct(ARRAY<INT64>) -> BOOL",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(ERROR('x'))",
            "array_is_distinct(ARRAY<INT64>) -> BOOL",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS INT64))",
                "ARRAY_IS_DISTINCT cannot be used on non-array type INT64",
            ),
            (
                "SELECT ARRAY_CONCAT(ERROR('x'), [1])",
                "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but \
                 was NULL",
            ),
            (
                "SELECT ARRAY_CONCAT(NULL, [1])",
                "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but \
                 was NULL",
            ),
        ],
        message,
    );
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
