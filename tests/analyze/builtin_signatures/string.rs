use super::{assert_call_shapes, catalog, output_types};
use crate::assert_outcomes_against;

#[test]
fn the_digest_family_lists_bytes_before_string() {
    for name in ["md5", "sha1", "sha256", "sha512"] {
        let upper = name.to_ascii_uppercase();
        assert_call_shapes(&[
            (
                &format!("SELECT {upper}(s) FROM t"),
                &format!("{name}(STRING) -> BYTES"),
            ),
            (
                &format!("SELECT {upper}(b) FROM t"),
                &format!("{name}(BYTES) -> BYTES"),
            ),
        ]);
        assert_outcomes_against(
            &catalog(),
            &[(
                format!("SELECT {upper}(flag) FROM t"),
                format!(
                    "No matching signature for function {upper}\n  Argument types: BOOL\n  \
                     Signature: {upper}(BYTES)\n    \
                     Argument 1: Unable to coerce type BOOL to expected type BYTES\n  \
                     Signature: {upper}(STRING)\n    \
                     Argument 1: Unable to coerce type BOOL to expected type STRING at [1:8]"
                )
                .as_str(),
            )],
        );
    }
}

#[test]
fn text_statistics_return_arrays_of_their_own_structs() {
    assert_eq!(
        output_types("SELECT BAG_OF_WORDS(['a']), TF_IDF(['a']) OVER() FROM UNNEST([1])"),
        [
            "ARRAY<STRUCT<term STRING, count INT64>>",
            "ARRAY<STRUCT<index STRING, value FLOAT64>>",
        ]
    );
}

#[test]
fn optional_search_arguments_bind_in_registry_order() {
    assert_eq!(
        output_types(
            "SELECT SEARCH(JSON '{\"x\":\"a\"}', 'a', analyzer_options => '{}', \
             analyzer => 'LOG_ANALYZER', json_scope => 'JSON_VALUES'), \
             TEXT_ANALYZE('a', analyzer_options => '{}', analyzer => 'LOG_ANALYZER')"
        ),
        ["BOOL", "ARRAY<STRING>"]
    );
}
