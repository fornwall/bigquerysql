use super::{assert_call_shapes, catalog, output_types};
use crate::{ACCEPTED_OUTRIGHT, assert_replies_against, message};
use bigquerysql::Error;

#[test]
fn string_functions_keep_their_string_and_bytes_overloads_apart() {
    assert_call_shapes(&[
        (
            "SELECT REPLACE(s, 'a', 'b') FROM t",
            "replace(STRING, STRING, STRING) -> STRING",
        ),
        ("SELECT TRIM(s) FROM t", "trim(STRING) -> STRING"),
        ("SELECT TRIM(b, b' ') FROM t", "trim(BYTES, BYTES) -> BYTES"),
        (
            "SELECT LTRIM(s, '_') FROM t",
            "ltrim(STRING, STRING) -> STRING",
        ),
        ("SELECT RTRIM(s) FROM t", "rtrim(STRING) -> STRING"),
        ("SELECT LPAD(s, 4) FROM t", "lpad(STRING, INT64) -> STRING"),
        ("SELECT LEFT(s, 2) FROM t", "left(STRING, INT64) -> STRING"),
        (
            "SELECT REPEAT(s, 2) FROM t",
            "repeat(STRING, INT64) -> STRING",
        ),
        ("SELECT ASCII(b) FROM t", "ascii(BYTES) -> INT64"),
        ("SELECT UNICODE(s) FROM t", "unicode(STRING) -> INT64"),
        ("SELECT CHR(i) FROM t", "chr(INT64) -> STRING"),
        (
            "SELECT SAFE_CONVERT_BYTES_TO_STRING(b) FROM t",
            "safe_convert_bytes_to_string(BYTES) -> STRING",
        ),
        ("SELECT SPLIT(s) FROM t", "split(STRING) -> ARRAY<STRING>"),
        (
            "SELECT SPLIT(b, b',') FROM t",
            "split(BYTES, BYTES) -> ARRAY<BYTES>",
        ),
        (
            "SELECT ARRAY_TO_STRING(SPLIT(s), '-') FROM t",
            "array_to_string(ARRAY<STRING>, STRING) -> STRING",
        ),
        (
            "SELECT INSTR(s, 'a') FROM t",
            "instr(STRING, STRING) -> INT64",
        ),
        (
            "SELECT INSTR(b, b'a', 1, 2) FROM t",
            "instr(BYTES, BYTES, INT64, INT64) -> INT64",
        ),
        ("SELECT SOUNDEX(s) FROM t", "soundex(STRING) -> STRING"),
        (
            "SELECT TRANSLATE(b, b'a', b'b') FROM t",
            "translate(BYTES, BYTES, BYTES) -> BYTES",
        ),
        (
            "SELECT INITCAP(s, ' ') FROM t",
            "initcap(STRING, STRING) -> STRING",
        ),
    ]);
    // The BYTES row of TRIM requires its delimiter, so it fails on arity rather than coercion.
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT TRIM(flag) FROM t",
                "No matching signature for function TRIM\n  Argument types: BOOL\n  \
                 Signature: TRIM(STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: TRIM(BYTES, BYTES)\n    \
                 Signature requires at least 2 arguments, found 1 argument",
            ),
            (
                "SELECT UNICODE(flag) FROM t",
                "No matching signature for function UNICODE\n  Argument types: BOOL\n  \
                 Signature: UNICODE(STRING)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING",
            ),
            (
                "SELECT INSTR(flag, 'a') FROM t",
                "No matching signature for function INSTR\n  Argument types: BOOL, STRING\n  \
                 Signature: INSTR(STRING, STRING, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: INSTR(BYTES, BYTES, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES",
            ),
            (
                "SELECT INITCAP(b) FROM t",
                "No matching signature for function INITCAP\n  Argument types: BYTES\n  \
                 Signature: INITCAP(STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type BYTES to expected type STRING",
            ),
        ],
        message,
    );
}

#[test]
fn the_code_point_conversions_take_a_concrete_int64_array() {
    assert_call_shapes(&[
        (
            "SELECT TO_CODE_POINTS(s) FROM t",
            "to_code_points(STRING) -> ARRAY<INT64>",
        ),
        (
            "SELECT CODE_POINTS_TO_STRING(TO_CODE_POINTS(s)) FROM t",
            "code_points_to_string(ARRAY<INT64>) -> STRING",
        ),
        (
            "SELECT CODE_POINTS_TO_BYTES(TO_CODE_POINTS(b)) FROM t",
            "code_points_to_bytes(ARRAY<INT64>) -> BYTES",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[(
            "SELECT CODE_POINTS_TO_STRING(flag) FROM t",
            "No matching signature for function CODE_POINTS_TO_STRING\n  \
             Argument types: BOOL\n  \
             Signature: CODE_POINTS_TO_STRING(ARRAY<INT64>)\n    \
             Argument 1: Unable to coerce type BOOL to expected type ARRAY<INT64>",
        )],
        message,
    );
}

#[test]
fn the_regexp_family_has_optionals_and_an_alias() {
    assert_call_shapes(&[
        (
            "SELECT REGEXP_CONTAINS(s, 'a') FROM t",
            "regexp_contains(STRING, STRING) -> BOOL",
        ),
        (
            "SELECT REGEXP_EXTRACT(s, 'a') FROM t",
            "regexp_extract(STRING, STRING) -> STRING",
        ),
        (
            "SELECT REGEXP_EXTRACT(s, 'a', 1, 1) FROM t",
            "regexp_extract(STRING, STRING, INT64, INT64) -> STRING",
        ),
        (
            "SELECT REGEXP_SUBSTR(s, 'a') FROM t",
            "regexp_extract(STRING, STRING) -> STRING",
        ),
        (
            "SELECT REGEXP_INSTR(b, b'a', 1, 2, 3) FROM t",
            "regexp_instr(BYTES, BYTES, INT64, INT64, INT64) -> INT64",
        ),
        (
            "SELECT REGEXP_REPLACE(s, 'a', 'b') FROM t",
            "regexp_replace(STRING, STRING, STRING) -> STRING",
        ),
        (
            "SELECT REGEXP_EXTRACT_ALL(s, 'a') FROM t",
            "regexp_extract_all(STRING, STRING) -> ARRAY<STRING>",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT REGEXP_EXTRACT(flag, 'a') FROM t",
                "No matching signature for function REGEXP_EXTRACT\n  \
                 Argument types: BOOL, STRING\n  \
                 Signature: REGEXP_EXTRACT(STRING, STRING, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: REGEXP_EXTRACT(BYTES, BYTES, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES",
            ),
            (
                "SELECT REGEXP_INSTR(flag, 'a') FROM t",
                "No matching signature for function REGEXP_INSTR\n  \
                 Argument types: BOOL, STRING\n  \
                 Signature: REGEXP_INSTR(STRING, STRING, [INT64], [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: REGEXP_INSTR(BYTES, BYTES, [INT64], [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES",
            ),
        ],
        message,
    );
}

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
        assert_replies_against(
            &catalog(),
            &[(
                format!("SELECT {upper}(flag) FROM t"),
                format!(
                    "No matching signature for function {upper}\n  Argument types: BOOL\n  \
                     Signature: {upper}(BYTES)\n    \
                     Argument 1: Unable to coerce type BOOL to expected type BYTES\n  \
                     Signature: {upper}(STRING)\n    \
                     Argument 1: Unable to coerce type BOOL to expected type STRING"
                )
                .as_str(),
            )],
            message,
        );
    }
}

#[test]
fn format_keeps_every_argument_and_positions_its_errors() {
    assert_call_shapes(&[
        (
            "SELECT FORMAT('%d %s %f', i, s, n) FROM t",
            "format(STRING, INT64, STRING, NUMERIC) -> STRING",
        ),
        (
            "SELECT FORMAT(s, flag) FROM t",
            "format(STRING, BOOL) -> STRING",
        ),
        (
            "SELECT FORMAT(NULL, flag) FROM t",
            "format(STRING, BOOL) -> STRING",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT FORMAT('%t / %T', STRUCT(1 AS a), [1, 2])",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT FORMAT('%p', j) FROM t", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%-10.3f', 1.0)", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%*.*f', 8, 2, f) FROM t", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%%')", ACCEPTED_OUTRIGHT),
            (
                "SELECT FORMAT(flag) FROM t",
                "ERROR: No matching signature for function FORMAT\n  Argument types: BOOL\n  \
                 Signature: FORMAT(STRING, [ANY, ...])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING [at 1:8]",
            ),
            (
                "SELECT FORMAT('%d', 'a')",
                "ERROR: Invalid type for argument 2 to FORMAT; Expected INT64; Got STRING \
                 [at 1:8]",
            ),
            (
                "SELECT FORMAT('%d')",
                "ERROR: Too few arguments to FORMAT for pattern \"%d\"; Expected 2; Got 1 \
                 [at 1:8]",
            ),
            (
                "SELECT FORMAT('x', 1)",
                "ERROR: Too many arguments to FORMAT for pattern \"x\"; Expected 1; Got 2 \
                 [at 1:8]",
            ),
            (
                "SELECT FORMAT('%q', 1)",
                "ERROR: Invalid format specifier character \"q\" in FORMAT string: \"%q\" \
                 [at 1:8]",
            ),
            (
                "SELECT FORMAT('%')",
                "ERROR: Invalid FORMAT string: \"%\" [at 1:8]",
            ),
        ],
        Error::upstream_string,
    );
}

#[test]
fn a_format_pattern_is_checked_before_arity_and_arguments() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT FORMAT('%1', 1)",
                "Invalid format specifier character \"1\" in FORMAT string: \"%1\"",
            ),
            (
                "SELECT FORMAT('%10.5', 1)",
                "Invalid format specifier character \"5\" in FORMAT string: \"%10.5\"",
            ),
            (
                "SELECT FORMAT('%*', 1)",
                "Invalid format specifier character \"*\" in FORMAT string: \"%*\"",
            ),
            (
                "SELECT FORMAT('%*.', 'a')",
                "Invalid format specifier character \".\" in FORMAT string: \"%*.\"",
            ),
            (
                "SELECT FORMAT('%5*d', 1, 2)",
                "Invalid format specifier character \"*\" in FORMAT string: \"%5*d\"",
            ),
            ("SELECT FORMAT('%', 1)", "Invalid FORMAT string: \"%\""),
            (
                "SELECT FORMAT('%\\x0a', 1)",
                "Invalid FORMAT string: \"%\\n\"",
            ),
            (
                "SELECT FORMAT('%é', 1)",
                "Invalid format specifier character \"é\" in FORMAT string: \"%é\"",
            ),
            (
                "SELECT FORMAT('%1\\x0ad', 1)",
                "Invalid format specifier character \"1\" in FORMAT string: \"%1\\nd\"",
            ),
            (
                "SELECT FORMAT('%\\x09', 1)",
                "Invalid format specifier character \"\\t\" in FORMAT string: \"%\\t\"",
            ),
            (
                "SELECT FORMAT('%\\x00', 1)",
                "Invalid format specifier character \"\\x00\" in FORMAT string: \"%\\x00\"",
            ),
            (
                "SELECT FORMAT('%\\x0850d', 1)",
                "Invalid format specifier character \"\\x08\" in FORMAT string: \
                 \"%\\x08\\x35\\x30\\x64\"",
            ),
            (
                "SELECT FORMAT('%q\\\\', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q\\\\\"",
            ),
            (
                "SELECT FORMAT('%q\"', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: '%q\"'",
            ),
            (
                "SELECT FORMAT(\"%q'\", 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q'\"",
            ),
            (
                "SELECT FORMAT('%\"', 1)",
                "Invalid format specifier character '\"' in FORMAT string: '%\"'",
            ),
            (
                "SELECT FORMAT('x\"y', 1, 2)",
                "Too many arguments to FORMAT for pattern 'x\"y'; Expected 1; Got 3",
            ),
            (
                "SELECT FORMAT('%d%q', 'a')",
                "Invalid format specifier character \"q\" in FORMAT string: \"%d%q\"",
            ),
            (
                "SELECT FORMAT('%u')",
                "Invalid format specifier character \"u\" in FORMAT string: \"%u\"",
            ),
            (
                "SELECT FORMAT('%q%1048577d', 1, 2)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q%1048577d\"",
            ),
            (
                "SELECT FORMAT('%1048577d', 1)",
                "Width 1048577 exceeds the maximum supported output width of FORMAT. \
                 Limit: 1048576",
            ),
            (
                "SELECT FORMAT('%1048577d%q', 1, 2)",
                "Width 1048577 exceeds the maximum supported output width of FORMAT. \
                 Limit: 1048576",
            ),
            (
                "SELECT FORMAT('%9999999999999999999d', 1)",
                "Width 9999999999999999999 exceeds the maximum supported output width of \
                 FORMAT. Limit: 1048576",
            ),
            (
                "SELECT FORMAT('%99999999999999999999d', 1)",
                "Width 99999999999999999999 exceeds the maximum supported output width of \
                 FORMAT. Limit: 1048576",
            ),
            (
                "SELECT FORMAT('%.1048577q', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%.1048577q\"",
            ),
            (
                "SELECT FORMAT('%s')",
                "Too few arguments to FORMAT for pattern \"%s\"; Expected 2; Got 1",
            ),
            (
                "SELECT FORMAT('%*d')",
                "Too few arguments to FORMAT for pattern \"%*d\"; Expected 3; Got 1",
            ),
            (
                "SELECT FORMAT('%d', 'a', 2)",
                "Too many arguments to FORMAT for pattern \"%d\"; Expected 2; Got 3",
            ),
            (
                "SELECT FORMAT('%*d', 'a', 1)",
                "Invalid type for argument 2 to FORMAT; Expected INT64; Got STRING",
            ),
            (
                "SELECT FORMAT('%.*f', 1.5, 1.0)",
                "Invalid type for argument 2 to FORMAT; Expected INT64; Got FLOAT64",
            ),
            (
                "SELECT FORMAT('%f', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected FLOAT64; Got INT64",
            ),
            (
                "SELECT FORMAT('%s', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected STRING; Got INT64",
            ),
            (
                "SELECT FORMAT('%p', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected JSON; Got INT64",
            ),
            (
                "SELECT FORMAT('%s%d', 1, 'a')",
                "Invalid type for argument 2 to FORMAT; Expected STRING; Got INT64",
            ),
            ("SELECT FORMAT('%1048576d', 1)", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%.1075f', 1.0)", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%.1048577d', 1)", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%.1048577s', 'a')", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%.2147483647g', 1.0)", ACCEPTED_OUTRIGHT),
            (
                "SELECT FORMAT('%.99999999999999999999999999999999f', 1.0)",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT FORMAT('%.f', 1.0)", ACCEPTED_OUTRIGHT),
            ("SELECT FORMAT('%.*f', 2, 1.0)", ACCEPTED_OUTRIGHT),
        ],
        message,
    );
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
