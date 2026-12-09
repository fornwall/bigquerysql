use super::{assert_call_shapes, catalog, output_types};
use crate::{ACCEPTED, assert_outcomes_against};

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
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT TRIM(flag) FROM t",
                "No matching signature for function TRIM\n  Argument types: BOOL\n  \
                 Signature: TRIM(STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: TRIM(BYTES, BYTES)\n    \
                 Signature requires at least 2 arguments, found 1 argument at [1:8]",
            ),
            (
                "SELECT UNICODE(flag) FROM t",
                "No matching signature for function UNICODE\n  Argument types: BOOL\n  \
                 Signature: UNICODE(STRING)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING at [1:8]",
            ),
            (
                "SELECT INSTR(flag, 'a') FROM t",
                "No matching signature for function INSTR\n  Argument types: BOOL, STRING\n  \
                 Signature: INSTR(STRING, STRING, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: INSTR(BYTES, BYTES, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
            ),
            (
                "SELECT INITCAP(b) FROM t",
                "No matching signature for function INITCAP\n  Argument types: BYTES\n  \
                 Signature: INITCAP(STRING, [STRING])\n    \
                 Argument 1: Unable to coerce type BYTES to expected type STRING at [1:8]",
            ),
        ],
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
    assert_outcomes_against(
        &catalog(),
        &[(
            "SELECT CODE_POINTS_TO_STRING(flag) FROM t",
            "No matching signature for function CODE_POINTS_TO_STRING\n  \
             Argument types: BOOL\n  \
             Signature: CODE_POINTS_TO_STRING(ARRAY<INT64>)\n    \
             Argument 1: Unable to coerce type BOOL to expected type ARRAY<INT64> at [1:8]",
        )],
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
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT REGEXP_EXTRACT(flag, 'a') FROM t",
                "No matching signature for function REGEXP_EXTRACT\n  \
                 Argument types: BOOL, STRING\n  \
                 Signature: REGEXP_EXTRACT(STRING, STRING, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: REGEXP_EXTRACT(BYTES, BYTES, [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
            ),
            (
                "SELECT REGEXP_INSTR(flag, 'a') FROM t",
                "No matching signature for function REGEXP_INSTR\n  \
                 Argument types: BOOL, STRING\n  \
                 Signature: REGEXP_INSTR(STRING, STRING, [INT64], [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
                 Signature: REGEXP_INSTR(BYTES, BYTES, [INT64], [INT64], [INT64])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
            ),
        ],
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
    assert_outcomes_against(
        &catalog(),
        &[
            ("SELECT FORMAT('%t / %T', STRUCT(1 AS a), [1, 2])", ACCEPTED),
            ("SELECT FORMAT('%p', j) FROM t", ACCEPTED),
            ("SELECT FORMAT('%-10.3f', 1.0)", ACCEPTED),
            ("SELECT FORMAT('%*.*f', 8, 2, f) FROM t", ACCEPTED),
            ("SELECT FORMAT('%%')", ACCEPTED),
            (
                "SELECT FORMAT(flag) FROM t",
                "No matching signature for function FORMAT\n  Argument types: BOOL\n  \
                 Signature: FORMAT(STRING, [ANY, ...])\n    \
                 Argument 1: Unable to coerce type BOOL to expected type STRING at [1:8]",
            ),
            (
                "SELECT FORMAT('%d', 'a')",
                "Invalid type for argument 2 to FORMAT; Expected INT64; Got STRING at [1:8]",
            ),
            (
                "SELECT FORMAT('%d')",
                "Too few arguments to FORMAT for pattern \"%d\"; Expected 2; Got 1 at [1:8]",
            ),
            (
                "SELECT FORMAT('x', 1)",
                "Too many arguments to FORMAT for pattern \"x\"; Expected 1; Got 2 at [1:8]",
            ),
            (
                "SELECT FORMAT('%q', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%')",
                "Invalid FORMAT string: \"%\" at [1:8]",
            ),
        ],
    );
}

#[test]
fn a_format_pattern_is_checked_before_arity_and_arguments() {
    assert_outcomes_against(
        &catalog(),
        &[
            (
                "SELECT FORMAT('%1', 1)",
                "Invalid format specifier character \"1\" in FORMAT string: \"%1\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%10.5', 1)",
                "Invalid format specifier character \"5\" in FORMAT string: \"%10.5\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%*', 1)",
                "Invalid format specifier character \"*\" in FORMAT string: \"%*\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%*.', 'a')",
                "Invalid format specifier character \".\" in FORMAT string: \"%*.\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%5*d', 1, 2)",
                "Invalid format specifier character \"*\" in FORMAT string: \"%5*d\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%', 1)",
                "Invalid FORMAT string: \"%\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%\\x0a', 1)",
                "Invalid FORMAT string: \"%\\n\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%é', 1)",
                "Invalid format specifier character \"é\" in FORMAT string: \"%é\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%1\\x0ad', 1)",
                "Invalid format specifier character \"1\" in FORMAT string: \"%1\\nd\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%\\x09', 1)",
                "Invalid format specifier character \"\\t\" in FORMAT string: \"%\\t\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%\\x00', 1)",
                "Invalid format specifier character \"\\x00\" in FORMAT string: \"%\\x00\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%\\x0850d', 1)",
                "Invalid format specifier character \"\\x08\" in FORMAT string: \
                 \"%\\x08\\x35\\x30\\x64\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%q\\\\', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q\\\\\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%q\"', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: '%q\"' at [1:8]",
            ),
            (
                "SELECT FORMAT(\"%q'\", 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q'\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%\"', 1)",
                "Invalid format specifier character '\"' in FORMAT string: '%\"' at [1:8]",
            ),
            (
                "SELECT FORMAT('x\"y', 1, 2)",
                "Too many arguments to FORMAT for pattern 'x\"y'; Expected 1; Got 3 at [1:8]",
            ),
            (
                "SELECT FORMAT('%d%q', 'a')",
                "Invalid format specifier character \"q\" in FORMAT string: \"%d%q\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%u')",
                "Invalid format specifier character \"u\" in FORMAT string: \"%u\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%q%1048577d', 1, 2)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%q%1048577d\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%1048577d', 1)",
                "Width 1048577 exceeds the maximum supported output width of FORMAT. \
                 Limit: 1048576 at [1:8]",
            ),
            (
                "SELECT FORMAT('%1048577d%q', 1, 2)",
                "Width 1048577 exceeds the maximum supported output width of FORMAT. \
                 Limit: 1048576 at [1:8]",
            ),
            (
                "SELECT FORMAT('%9999999999999999999d', 1)",
                "Width 9999999999999999999 exceeds the maximum supported output width of \
                 FORMAT. Limit: 1048576 at [1:8]",
            ),
            (
                "SELECT FORMAT('%99999999999999999999d', 1)",
                "Width 99999999999999999999 exceeds the maximum supported output width of \
                 FORMAT. Limit: 1048576 at [1:8]",
            ),
            (
                "SELECT FORMAT('%.1048577q', 1)",
                "Invalid format specifier character \"q\" in FORMAT string: \"%.1048577q\" at [1:8]",
            ),
            (
                "SELECT FORMAT('%s')",
                "Too few arguments to FORMAT for pattern \"%s\"; Expected 2; Got 1 at [1:8]",
            ),
            (
                "SELECT FORMAT('%*d')",
                "Too few arguments to FORMAT for pattern \"%*d\"; Expected 3; Got 1 at [1:8]",
            ),
            (
                "SELECT FORMAT('%d', 'a', 2)",
                "Too many arguments to FORMAT for pattern \"%d\"; Expected 2; Got 3 at [1:8]",
            ),
            (
                "SELECT FORMAT('%*d', 'a', 1)",
                "Invalid type for argument 2 to FORMAT; Expected INT64; Got STRING at [1:8]",
            ),
            (
                "SELECT FORMAT('%.*f', 1.5, 1.0)",
                "Invalid type for argument 2 to FORMAT; Expected INT64; Got FLOAT64 at [1:8]",
            ),
            (
                "SELECT FORMAT('%f', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected FLOAT64; Got INT64 at [1:8]",
            ),
            (
                "SELECT FORMAT('%s', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected STRING; Got INT64 at [1:8]",
            ),
            (
                "SELECT FORMAT('%p', i) FROM t",
                "Invalid type for argument 2 to FORMAT; Expected JSON; Got INT64 at [1:8]",
            ),
            (
                "SELECT FORMAT('%s%d', 1, 'a')",
                "Invalid type for argument 2 to FORMAT; Expected STRING; Got INT64 at [1:8]",
            ),
            ("SELECT FORMAT('%1048576d', 1)", ACCEPTED),
            ("SELECT FORMAT('%.1075f', 1.0)", ACCEPTED),
            ("SELECT FORMAT('%.1048577d', 1)", ACCEPTED),
            ("SELECT FORMAT('%.1048577s', 'a')", ACCEPTED),
            ("SELECT FORMAT('%.2147483647g', 1.0)", ACCEPTED),
            (
                "SELECT FORMAT('%.99999999999999999999999999999999f', 1.0)",
                ACCEPTED,
            ),
            ("SELECT FORMAT('%.f', 1.0)", ACCEPTED),
            ("SELECT FORMAT('%.*f', 2, 1.0)", ACCEPTED),
        ],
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

#[test]
fn the_zstd_functions_take_a_level_by_position_or_name_and_a_size_limit_by_name() {
    assert_call_shapes(&[
        (
            "SELECT ZSTD_COMPRESS(b) FROM t",
            "zstd_compress(BYTES, INT64) -> BYTES",
        ),
        (
            "SELECT ZSTD_COMPRESS(s, level => 22) FROM t",
            "zstd_compress(STRING, INT64) -> BYTES",
        ),
        (
            "SELECT ZSTD_DECOMPRESS_TO_STRING(b) FROM t",
            "zstd_decompress_to_string(BYTES, INT64) -> STRING",
        ),
    ]);
    // BigQuery dry runs on 2026-12-09.
    assert_outcomes_against(
        &catalog(),
        &[
            ("SELECT ZSTD_COMPRESS(b'x')", ACCEPTED),
            ("SELECT ZSTD_COMPRESS('x', level => 22)", ACCEPTED),
            ("SELECT ZSTD_COMPRESS(NULL)", ACCEPTED),
            ("SELECT ZSTD_DECOMPRESS_TO_BYTES(b'x')", ACCEPTED),
            (
                "SELECT ZSTD_DECOMPRESS_TO_STRING(b'x', size_limit => 10)",
                ACCEPTED,
            ),
            (
                "SELECT ZSTD_COMPRESS()",
                "No matching signature for function ZSTD_COMPRESS with no arguments\n  Signature: ZSTD_COMPRESS(BYTES, [INT64])\n    Signature requires at least 1 argument, found 0 arguments\n  Signature: ZSTD_COMPRESS(STRING, [INT64])\n    Signature requires at least 1 argument, found 0 arguments at [1:8]",
            ),
            (
                "SELECT ZSTD_COMPRESS(b'x', 'a')",
                "No matching signature for function ZSTD_COMPRESS\n  Argument types: BYTES, STRING\n  Signature: ZSTD_COMPRESS(BYTES, [INT64])\n    Argument 2: Unable to coerce type STRING to expected type INT64\n  Signature: ZSTD_COMPRESS(STRING, [INT64])\n    Argument 1: Unable to coerce type BYTES to expected type STRING at [1:8]",
            ),
            (
                "SELECT ZSTD_COMPRESS(b'x', size_limit => 1)",
                "No matching signature for function ZSTD_COMPRESS\n  Argument types: BYTES, size_limit => INT64\n  Signature: ZSTD_COMPRESS(BYTES, [[level=>]INT64])\n    Named argument `size_limit` does not exist in signature\n  Signature: ZSTD_COMPRESS(STRING, [[level=>]INT64])\n    Named argument `size_limit` does not exist in signature at [1:8]",
            ),
            (
                "SELECT ZSTD_COMPRESS(b'x', level => 1, level => 2)",
                "No matching signature for function ZSTD_COMPRESS\n  Argument types: BYTES, level => INT64, level => INT64\n  Signature: ZSTD_COMPRESS(BYTES, [[level=>]INT64])\n    Signature accepts at most 2 arguments, found 3 arguments\n  Signature: ZSTD_COMPRESS(STRING, [[level=>]INT64])\n    Signature accepts at most 2 arguments, found 3 arguments at [1:8]",
            ),
            (
                "SELECT ZSTD_DECOMPRESS_TO_BYTES(b'x', 10)",
                "No matching signature for function ZSTD_DECOMPRESS_TO_BYTES\n  Argument types: BYTES, INT64\n  Signature: ZSTD_DECOMPRESS_TO_BYTES(BYTES, [size_limit => INT64])\n    Positional argument at 2 is invalid because argument `size_limit` can only be referred to by name at [1:8]",
            ),
            (
                "SELECT ZSTD_DECOMPRESS_TO_BYTES(b'x', size_limit => 1.5)",
                "No matching signature for function ZSTD_DECOMPRESS_TO_BYTES\n  Argument types: BYTES, size_limit => FLOAT64\n  Signature: ZSTD_DECOMPRESS_TO_BYTES(BYTES, [size_limit => INT64])\n    Named argument `size_limit`: Unable to coerce type FLOAT64 to expected type INT64 at [1:8]",
            ),
            (
                "SELECT ZSTD_DECOMPRESS_TO_STRING(1)",
                "No matching signature for function ZSTD_DECOMPRESS_TO_STRING\n  Argument types: INT64\n  Signature: ZSTD_DECOMPRESS_TO_STRING(BYTES, [size_limit => INT64])\n    Argument 1: Unable to coerce type INT64 to expected type BYTES at [1:8]",
            ),
            (
                "SELECT SAFE.ZSTD_COMPRESS(b'x')",
                "SAFE with function zstd_compress is not supported.",
            ),
            (
                "SELECT ZSTD_COMPRESS(DISTINCT b'x')",
                "Non-aggregate function ZSTD_COMPRESS cannot be called with DISTINCT at [1:8]",
            ),
            (
                "CREATE TABLE sq_scratch.zz_zstd (a BYTES DEFAULT ZSTD_COMPRESS(b'x'))",
                "Invalid default value expression for column a; Found unsupported function call 'ZSTD_COMPRESS'",
            ),
            (
                "CREATE TABLE sq_scratch.zz_zstd (a INT64) OPTIONS (description = \
                 ZSTD_DECOMPRESS_TO_STRING(b'x'))",
                "Found unsupported function call 'ZSTD_DECOMPRESS_TO_STRING'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
        ],
    );
}
