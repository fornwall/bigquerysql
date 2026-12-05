use super::{assert_call_shapes, catalog};
use crate::{ACCEPTED_OUTRIGHT, assert_replies_against, message};

#[test]
fn json_extract_string_array_has_string_and_json_rows() {
    assert_call_shapes(&[
        (
            "SELECT JSON_EXTRACT_STRING_ARRAY('[\"a\"]')",
            "json_extract_string_array(STRING) -> ARRAY<STRING>",
        ),
        (
            "SELECT JSON_EXTRACT_STRING_ARRAY('{\"a\":[\"foo\"]}', '$.a')",
            "json_extract_string_array(STRING, STRING) -> ARRAY<STRING>",
        ),
        (
            "SELECT JSON_EXTRACT_STRING_ARRAY(j) FROM t",
            "json_extract_string_array(JSON) -> ARRAY<STRING>",
        ),
        (
            "SELECT JSON_EXTRACT_STRING_ARRAY(j, '$.a') FROM t",
            "json_extract_string_array(JSON, STRING) -> ARRAY<STRING>",
        ),
        (
            "SELECT JSON_EXTRACT_STRING_ARRAY(NULL)",
            "json_extract_string_array(STRING) -> ARRAY<STRING>",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT JSON_EXTRACT_STRING_ARRAY(1)",
                "No matching signature for function JSON_EXTRACT_STRING_ARRAY\n  \
                 Argument types: INT64\n  \
                 Signature: JSON_EXTRACT_STRING_ARRAY(STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type INT64 to expected type STRING\n  \
                 Signature: JSON_EXTRACT_STRING_ARRAY(JSON, [STRING])\n    \
                 Argument 1: Unable to coerce type INT64 to expected type JSON",
            ),
            (
                "SELECT JSON_EXTRACT_STRING_ARRAY('[\"a\"]', '$', '$')",
                "No matching signature for function JSON_EXTRACT_STRING_ARRAY\n  \
                 Argument types: STRING, STRING, STRING\n  \
                 Signature: JSON_EXTRACT_STRING_ARRAY(STRING, [STRING])\n    \
                 Signature accepts at most 2 arguments, found 3 arguments\n  \
                 Signature: JSON_EXTRACT_STRING_ARRAY(JSON, [STRING])\n    \
                 Signature accepts at most 2 arguments, found 3 arguments",
            ),
            (
                "SELECT JSON_EXTRACT_STRING_ARRAY(COLLATE('[\"a\"]', 'und:ci'))",
                "Collation is not allowed on argument 1 (\"und:ci\"). \
                 Use COLLATE(arg, '') to remove collation",
            ),
        ],
        message,
    );
}

#[test]
fn safe_json_and_string_verdicts_are_per_overload() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT SAFE.JSON_EXTRACT_STRING_ARRAY(JSON '[\"a\"]')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.JSON_VALUE_ARRAY(JSON '[1]')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.JSON_EXTRACT_ARRAY(JSON '[1]')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.JSON_QUERY_ARRAY(JSON '[1]')",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT SAFE.JSON_VALUE(JSON '1')", ACCEPTED_OUTRIGHT),
            (
                "SELECT SAFE.JSON_VALUE(CAST(NULL AS JSON), '$.a')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.JSON_EXTRACT_SCALAR(JSON '1')",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT SAFE.JSON_EXTRACT(JSON '1', '$')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.JSON_QUERY(JSON '1', '$')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.INT64(JSON '1')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.BOOL(JSON 'true')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.FLOAT64(JSON '1.0')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.STRING(JSON '\"a\"')", ACCEPTED_OUTRIGHT),
            (
                "SELECT SAFE.STRING(TIMESTAMP '2020-01-01 00:00:00')",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT SAFE.PARSE_JSON('1')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.RANGE_BUCKET(1, [1, 2])", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.COLLATE('a', '')", ACCEPTED_OUTRIGHT),
            ("SELECT SAFE.FORMAT('%d', 1)", ACCEPTED_OUTRIGHT),
            (
                "SELECT SAFE.JSON_EXTRACT_STRING_ARRAY('[\"a\"]')",
                "SAFE with function json_extract_string_array is not supported.",
            ),
            (
                "SELECT SAFE.JSON_VALUE_ARRAY('[1]')",
                "SAFE with function json_value_array is not supported.",
            ),
            (
                "SELECT SAFE.JSON_EXTRACT_ARRAY('[1]')",
                "SAFE with function json_extract_array is not supported.",
            ),
            (
                "SELECT SAFE.JSON_QUERY_ARRAY('[1]')",
                "SAFE with function json_query_array is not supported.",
            ),
            (
                "SELECT SAFE.JSON_VALUE('{\"a\":1}', '$.a')",
                "SAFE with function json_value is not supported.",
            ),
            (
                "SELECT SAFE.JSON_EXTRACT_SCALAR('1')",
                "SAFE with function json_extract_scalar is not supported.",
            ),
            (
                "SELECT SAFE.JSON_EXTRACT('{\"a\":1}', '$.a')",
                "SAFE with function json_extract is not supported.",
            ),
            (
                "SELECT SAFE.JSON_QUERY('{\"a\":1}', '$.a')",
                "SAFE with function json_query is not supported.",
            ),
            (
                "SELECT SAFE.JSON_VALUE(CAST(NULL AS STRING), '$.a')",
                "SAFE with function json_value is not supported.",
            ),
            (
                "SELECT SAFE.JSON_VALUE(NULL, '$.a')",
                "SAFE with function json_value is not supported.",
            ),
            (
                "SELECT SAFE.STRING(DATE '2020-01-01')",
                "SAFE with function string is not supported.",
            ),
            (
                "SELECT SAFE.STRING(TIME '12:00:00')",
                "SAFE with function string is not supported.",
            ),
            (
                "SELECT SAFE.STRING(DATETIME '2020-01-01 00:00:00')",
                "SAFE with function string is not supported.",
            ),
            (
                "SELECT SAFE.JSON_TYPE(JSON '1')",
                "SAFE with function json_type is not supported.",
            ),
            (
                "SELECT SAFE.LAX_INT64(JSON '1')",
                "SAFE with function lax_int64 is not supported.",
            ),
            (
                "SELECT SAFE.LAX_BOOL(JSON 'true')",
                "SAFE with function lax_bool is not supported.",
            ),
            (
                "SELECT SAFE.LAX_STRING(JSON '\"a\"')",
                "SAFE with function lax_string is not supported.",
            ),
            (
                "SELECT SAFE.LAX_FLOAT64(JSON '1.0')",
                "SAFE with function lax_float64 is not supported.",
            ),
            (
                "SELECT SAFE.TO_JSON(1)",
                "SAFE with function to_json is not supported.",
            ),
            (
                "SELECT SAFE.TO_JSON_STRING(1)",
                "SAFE with function to_json_string is not supported.",
            ),
        ],
        message,
    );
}
