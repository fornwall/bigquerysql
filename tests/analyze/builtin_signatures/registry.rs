use super::{analyzed, assert_call_shapes, builtin_call, catalog, literal_values};
use crate::assert_outcomes_against;
use bigquerysql::resolved::BuiltinFunction;
use bigquerysql::{analyze, resolved as r};

#[test]
fn named_arguments_bind_and_materialize_their_defaults() {
    assert_call_shapes(&[
        (
            "SELECT PARSE_JSON('{}')",
            "parse_json(STRING, STRING) -> JSON",
        ),
        (
            "SELECT PARSE_JSON('{}', wide_number_mode => 'round')",
            "parse_json(STRING, STRING) -> JSON",
        ),
        ("SELECT TO_JSON(1)", "to_json(INT64, BOOL) -> JSON"),
        (
            "SELECT TO_JSON(1, stringify_wide_numbers => true)",
            "to_json(INT64, BOOL) -> JSON",
        ),
        (
            "SELECT MAKE_INTERVAL(second => 1, year => 2)",
            "make_interval(INT64, INT64, INT64, INT64, INT64, INT64) -> INTERVAL",
        ),
        (
            "SELECT CONTAINS_SUBSTR('abc', 'b')",
            "contains_substr(STRING, STRING, STRING) -> BOOL",
        ),
        (
            "SELECT CONTAINS_SUBSTR('abc', 'b', json_scope => 'JSON_VALUES')",
            "contains_substr(STRING, STRING, STRING) -> BOOL",
        ),
        // EDIT_DISTANCE's named-only tail has no default, so an unwritten one adds no argument.
        (
            "SELECT EDIT_DISTANCE('kitten', 'sitting')",
            "edit_distance(STRING, STRING) -> INT64",
        ),
        (
            "SELECT EDIT_DISTANCE('abcdefg', 'a', max_distance => 2)",
            "edit_distance(STRING, STRING, INT64) -> INT64",
        ),
        (
            "SELECT EDIT_DISTANCE(b'ab', b'cd', max_distance => NULL)",
            "edit_distance(BYTES, BYTES, INT64) -> INT64",
        ),
    ]);
    let statement = analyzed("SELECT CONTAINS_SUBSTR('abc', 'b')");
    let (args, _) = builtin_call(&statement, BuiltinFunction::ContainsSubstr);
    assert_eq!(
        literal_values(&args[2..]),
        [r::Value::String("JSON_VALUES".into())]
    );
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT PARSE_JSON('{}', 'exact')",
                "No matching signature for function PARSE_JSON\n  \
                 Argument types: STRING, STRING\n  \
                 Signature: PARSE_JSON(STRING, [wide_number_mode => STRING])\n    \
                 Positional argument at 2 is invalid because argument `wide_number_mode` can \
                 only be referred to by name at [1:8]",
            ),
            (
                "SELECT TO_JSON(1, false)",
                "No matching signature for function TO_JSON\n  \
                 Argument types: INT64, BOOL\n  \
                 Signature: TO_JSON(T1, [stringify_wide_numbers => BOOL])\n    \
                 Positional argument at 2 is invalid because argument `stringify_wide_numbers` \
                 can only be referred to by name at [1:8]",
            ),
            (
                "SELECT CONTAINS_SUBSTR('a', 'a', 'JSON_VALUES')",
                "No matching signature for function DREMELGOOGLESQL:CONTAINS_SUBSTR\n  \
                 Argument types: STRING, STRING, STRING\n  \
                 Signature: CONTAINS_SUBSTR(ANY, STRING, [json_scope => STRING])\n    \
                 Positional argument at 3 is invalid because argument `json_scope` can only be \
                 referred to by name at [1:8]",
            ),
            (
                "SELECT EDIT_DISTANCE('a', 'b', 2)",
                "No matching signature for function EDIT_DISTANCE\n  \
                 Argument types: STRING, STRING, INT64\n  \
                 Signature: EDIT_DISTANCE(STRING, STRING, [max_distance => INT64])\n    \
                 Positional argument at 3 is invalid because argument `max_distance` can only \
                 be referred to by name\n  \
                 Signature: EDIT_DISTANCE(BYTES, BYTES, [max_distance => INT64])\n    \
                 Positional argument at 3 is invalid because argument `max_distance` can only \
                 be referred to by name at [1:8]",
            ),
        ],
    );
}

#[test]
fn googlesql_functions_bigquery_lacks_are_not_found() {
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT NO_SUCH_FUNC(1)",
                "Function not found: NO_SUCH_FUNC at [1:8]",
            ),
            (
                "SELECT RADIANS(360)",
                "Function not found: RADIANS at [1:8]",
            ),
            (
                "SELECT DEGREES(1.0)",
                "Function not found: DEGREES at [1:8]",
            ),
            ("SELECT UCASE('a')", "Function not found: UCASE at [1:8]"),
            (
                "SELECT DOUBLE(JSON '1')",
                "Function not found: DOUBLE at [1:8]",
            ),
            (
                "SELECT REGEXP_MATCH('abc', 'b')",
                "Function not found: REGEXP_MATCH at [1:8]",
            ),
            (
                "SELECT BIT_CAST_TO_INT64(1)",
                "Function not found: BIT_CAST_TO_INT64 at [1:8]",
            ),
            (
                "SELECT BIT_CAST_TO_UINT32(1)",
                "Function not found: BIT_CAST_TO_UINT32 at [1:8]",
            ),
            (
                "SELECT NULLIFERROR(1)",
                "Function not found: NULLIFERROR at [1:8]",
            ),
            (
                "SELECT ADD_MONTHS(DATE '2020-01-01', 1)",
                "Function not found: ADD_MONTHS at [1:8]",
            ),
            (
                "SELECT NEXT_DAY(DATE '2020-01-01', 'MONDAY')",
                "Function not found: NEXT_DAY at [1:8]",
            ),
            (
                "SELECT MONTHS_BETWEEN(DATE '2020-03-01', DATE '2020-01-01')",
                "Function not found: MONTHS_BETWEEN at [1:8]",
            ),
            (
                "SELECT ZSTD_COMPRESS('a')",
                "Function not found: ZSTD_COMPRESS at [1:8]",
            ),
            (
                "SELECT ZSTD_DECOMPRESS_TO_STRING(b'x')",
                "Function not found: ZSTD_DECOMPRESS_TO_STRING at [1:8]",
            ),
            (
                "SELECT TO_SECONDS_INTERVAL(INTERVAL 1 DAY)",
                "Function not found: TO_SECONDS_INTERVAL at [1:8]",
            ),
            (
                "SELECT SPLIT_SUBSTR('a', 'b', 1)",
                "Function not found: SPLIT_SUBSTR at [1:8]",
            ),
            (
                "SELECT INT64_ARRAY(JSON '[1]')",
                "Function not found: INT64_ARRAY at [1:8]",
            ),
            (
                "SELECT STRING_ARRAY(JSON '[\"a\"]')",
                "Function not found: STRING_ARRAY at [1:8]",
            ),
            (
                "SELECT INT32(JSON '1')",
                "Function not found: INT32; Did you mean int64? at [1:8]",
            ),
            (
                "SELECT IFERROR(1, 2)",
                "Function not found: IFERROR; Did you mean error? at [1:8]",
            ),
            // Measured 2026-12-05.
            (
                "SELECT LCASE('A')",
                "Function not found: LCASE; Did you mean last? at [1:8]",
            ),
        ],
    );
}

#[test]
fn an_unknown_function_suggests_a_similar_builtin() {
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT SUMM(1)",
                "Function not found: SUMM; Did you mean sum? at [1:8]",
            ),
            (
                "SELECT sUmM(1)",
                "Function not found: sUmM; Did you mean sum? at [1:8]",
            ),
            (
                "SELECT ARRAY_LENGTHX([1])",
                "Function not found: ARRAY_LENGTHX; Did you mean array_length? at [1:8]",
            ),
            (
                "SELECT totally_unknown_fn(1)",
                "Function not found: totally_unknown_fn at [1:8]",
            ),
            (
                "SELECT SUMM(1) @{k=1}",
                "Function not found: SUMM; Did you mean sum? at [1:8]",
            ),
            (
                "SELECT SAFE.SUMM(1)",
                "Function not found: SUMM; Did you mean SAFE.sum? at [1:8]",
            ),
            (
                "SELECT safe.ARRAY_LENGTHX([1])",
                "Function not found: ARRAY_LENGTHX; Did you mean safe.array_length? at [1:8]",
            ),
            (
                "SELECT `not fn`(1)",
                "Function not found: `not fn` at [1:8]",
            ),
            ("SELECT `a.b`(1)", "Function not found: `a.b` at [1:8]"),
            (
                "SELECT SUMM(1) @{k=1} OVER () FROM UNNEST([1])",
                "Function not found: SUMM; Did you mean sum? at [1:8]",
            ),
        ],
    );
    let lcase = crate::rejected_against(&catalog(), "SELECT LCASE('a') OVER () FROM UNNEST([1])");
    assert!(
        lcase
            .message()
            .starts_with("Function not found: LCASE; Did you mean ")
    );
}

#[test]
fn no_registered_builtin_name_is_reported_as_not_found() {
    let not_found: Vec<String> = BuiltinFunction::ALL
        .iter()
        .filter(|builtin| !builtin.name().starts_with('$'))
        .map(|builtin| format!("SELECT {}()", builtin.name()))
        .filter_map(|sql| analyze(&sql, &catalog()).err())
        .map(|error| error.to_string())
        .filter(|rendered| rendered.starts_with("Function not found"))
        .collect();
    assert_eq!(not_found, Vec::<String>::new());
}

#[test]
fn flatten_counts_its_arguments_and_is_otherwise_not_found() {
    // BigQuery dry runs, 2026-11-07 to 2026-12-09.
    let arity = "Number of arguments does not match for function FLATTEN. Supported signature: \
                 FLATTEN(ARRAY, [depth => INT64]) at [1:8]";
    assert_outcomes_against(
        &catalog(),
        &[
            ("SELECT FLATTEN()", arity),
            ("SELECT flatten()", arity),
            ("SELECT SAFE.FLATTEN()", arity),
            ("SELECT FLATTEN(1, 2, 3)", arity),
            ("SELECT FLATTEN(1, depth => 1, x => 2)", arity),
            (
                "SELECT FLATTEN(DISTINCT 1)",
                "Non-aggregate function FLATTEN cannot be called with DISTINCT at [1:8]",
            ),
            ("SELECT FLATTEN(1)", "Function not found: FLATTEN at [1:8]"),
            (
                "SELECT FLATTEN([1], depth => 1)",
                "Function not found: FLATTEN at [1:8]",
            ),
            (
                "SELECT [1].FLATTEN()",
                "Function not found: FLATTEN at [1:12]",
            ),
        ],
    );
}

#[test]
fn registered_argument_names_reach_the_resolved_signature() {
    let names = |sql: &str, builtin| {
        let statement = analyzed(sql);
        let (_, signature) = builtin_call(&statement, builtin);
        signature
            .iter()
            .map(|argument| argument.name().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let named = |names: &[&str]| {
        names
            .iter()
            .map(|name| Some(name.to_string()))
            .collect::<Vec<_>>()
    };
    // Only JSON_KEYS's third slot has a name.
    assert_eq!(
        names(
            "SELECT JSON_KEYS(JSON '{}', 1, mode => 'lax')",
            BuiltinFunction::JsonKeys
        ),
        [None, None, Some("mode".to_owned())]
    );
    // A name belongs to the slot, whether the call wrote it or left it to its default.
    assert_eq!(
        names(
            "SELECT MAKE_INTERVAL(1, day => 3)",
            BuiltinFunction::MakeInterval
        ),
        named(&["year", "month", "day", "hour", "minute", "second"])
    );
    // All-required named slots cannot use the nameless each-argument-required shorthand.
    assert_eq!(
        names(
            "SELECT ARRAY_SLICE([1, 2], 0, -1)",
            BuiltinFunction::ArraySlice
        ),
        named(&["array_to_slice", "start_offset", "end_offset"])
    );
    assert_eq!(
        names(
            "SELECT REGEXP_EXTRACT('abc', 'b')",
            BuiltinFunction::RegexpExtract
        ),
        [None, None, None, None]
    );
    assert_eq!(
        names(
            "SELECT STARTS_WITH('abc', 'a')",
            BuiltinFunction::StartsWith
        ),
        [None, None]
    );
}
