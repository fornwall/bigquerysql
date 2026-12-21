use super::output_types;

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
