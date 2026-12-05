use super::assert_replies_against;
use super::reply;
use bigquerysql::analyze;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{Column, Error, SimpleCatalog, SimpleTable, Type, resolved as r};

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("i", Type::Int64),
                Column::new("f", Type::Float64),
                Column::new("n", Type::Numeric),
                Column::new("s", Type::String),
                Column::new("b", Type::Bytes),
                Column::new("flag", Type::Bool),
                Column::new("j", Type::Json),
            ],
        ))
        .with_table(SimpleTable::new(
            "temporal",
            vec![
                Column::new("d", Type::Date),
                Column::new("ts", Type::Timestamp),
                Column::new("dt", Type::Datetime),
                Column::new("tm", Type::Time),
            ],
        ))
}

fn analyzed(sql: &str) -> r::Statement {
    super::analyzed_against(&catalog(), sql)
}

fn call_shape(sql: &str) -> String {
    fn shape(function: &bigquerysql::Function, args: &[r::Expr], ty: &Type) -> String {
        format!(
            "{function}({}) -> {ty}",
            args.iter()
                .map(|a| a.ty().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn find(expr: &r::Expr) -> Option<String> {
        match expr {
            r::Expr::FunctionCall {
                function, args, ty, ..
            } => Some(shape(function, args, ty)),
            r::Expr::AggregateFunctionCall(call) => {
                Some(shape(&call.function, &call.args, &call.ty))
            }
            r::Expr::AnalyticFunctionCall(call) => {
                Some(shape(&call.function, &call.args, &call.ty))
            }
            _ => None,
        }
    }
    let stmt = analyzed(sql);
    let dump = stmt.debug_string();
    let r::Statement::Query(query) = &stmt else {
        panic!("`{sql}` is not a query:\n{dump}");
    };
    query
        .query
        .descendants()
        .filter_map(Node::as_scan)
        .find_map(|scan| match scan {
            r::Scan::Project(project) => project.exprs.iter().find_map(|c| find(&c.expr)),
            r::Scan::Aggregate(aggregate) => aggregate
                .base
                .aggregate_list
                .iter()
                .chain(&aggregate.base.group_by_list)
                .find_map(|c| find(&c.expr)),
            r::Scan::Analytic(analytic) => analytic
                .function_group_list
                .iter()
                .flat_map(|group| &group.analytic_function_list)
                .find_map(|c| find(&c.expr)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no function call in `{sql}`:\n{dump}"))
}

fn rejection(sql: &str) -> String {
    match analyze(sql, &catalog()) {
        Err(Error::Analysis { message, .. }) => message,
        other => panic!("expected an analysis error for `{sql}`, got {other:?}"),
    }
}

fn upstream_error(sql: &str) -> String {
    match analyze(sql, &catalog()) {
        Err(e) => e.upstream_string(),
        Ok(_) => panic!("expected an analysis error for `{sql}`, but it resolved"),
    }
}

#[track_caller]
fn assert_call_shapes(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(call_shape(sql), *want, "for `{sql}`");
    }
}

#[track_caller]
fn assert_rejections(cases: &[(&str, &str)]) {
    for (sql, message) in cases {
        assert_eq!(rejection(sql), *message, "{sql}");
    }
}

#[track_caller]
fn assert_upstream_errors(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(upstream_error(sql), *want, "{sql}");
    }
}

fn signature_lines(sql: &str) -> Vec<String> {
    rejection(sql)
        .lines()
        .filter(|l| l.trim_start().starts_with("Signature: "))
        .map(|l| l.trim().to_string())
        .collect()
}

#[test]
fn the_string_library_keeps_its_two_kinds_apart() {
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
    ]);
    assert_eq!(
        signature_lines("SELECT TRIM(flag) FROM t"),
        [
            "Signature: TRIM(STRING, [STRING])",
            "Signature: TRIM(BYTES, BYTES)"
        ]
    );
    assert!(
        rejection("SELECT TRIM(flag) FROM t")
            .contains("Signature requires at least 2 arguments, found 1 argument"),
        "the BYTES row's required delimiter is an arity failure, not a coercion one"
    );
    assert_eq!(
        signature_lines("SELECT UNICODE(flag) FROM t"),
        ["Signature: UNICODE(STRING)"]
    );
}

#[test]
fn the_additional_string_functions_ride_their_feature() {
    assert_call_shapes(&[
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
    assert_eq!(
        signature_lines("SELECT INSTR(flag, 'a') FROM t"),
        [
            "Signature: INSTR(STRING, STRING, [INT64], [INT64])",
            "Signature: INSTR(BYTES, BYTES, [INT64], [INT64])",
        ]
    );
    assert_eq!(
        signature_lines("SELECT INITCAP(b) FROM t"),
        ["Signature: INITCAP(STRING, [STRING])"]
    );
}

#[test]
fn the_code_point_conversions_take_a_concrete_int64_array() {
    assert_eq!(
        call_shape("SELECT TO_CODE_POINTS(s) FROM t"),
        "to_code_points(STRING) -> ARRAY<INT64>"
    );
    assert_eq!(
        call_shape("SELECT CODE_POINTS_TO_STRING(TO_CODE_POINTS(s)) FROM t"),
        "code_points_to_string(ARRAY<INT64>) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT CODE_POINTS_TO_BYTES(TO_CODE_POINTS(b)) FROM t"),
        "code_points_to_bytes(ARRAY<INT64>) -> BYTES"
    );
    assert_eq!(
        rejection("SELECT CODE_POINTS_TO_STRING(flag) FROM t"),
        "No matching signature for function CODE_POINTS_TO_STRING\n  \
         Argument types: BOOL\n  \
         Signature: CODE_POINTS_TO_STRING(ARRAY<INT64>)\n    \
         Argument 1: Unable to coerce type BOOL to expected type ARRAY<INT64>"
    );
}

#[test]
fn the_regexp_family_carries_bigquerys_optionals_and_its_alias() {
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
    assert_eq!(
        signature_lines("SELECT REGEXP_EXTRACT(flag, 'a') FROM t"),
        [
            "Signature: REGEXP_EXTRACT(STRING, STRING, [INT64], [INT64])",
            "Signature: REGEXP_EXTRACT(BYTES, BYTES, [INT64], [INT64])",
        ]
    );
    assert_eq!(
        signature_lines("SELECT REGEXP_INSTR(flag, 'a') FROM t"),
        [
            "Signature: REGEXP_INSTR(STRING, STRING, [INT64], [INT64], [INT64])",
            "Signature: REGEXP_INSTR(BYTES, BYTES, [INT64], [INT64], [INT64])",
        ]
    );
    assert_eq!(
        rejection("SELECT REGEXP_MATCH(s, 'a') FROM t"),
        "Function not found: REGEXP_MATCH"
    );
}

#[test]
fn the_digest_family_lists_bytes_before_string() {
    for name in ["md5", "sha1", "sha256", "sha512"] {
        let upper = name.to_ascii_uppercase();
        assert_eq!(
            call_shape(&format!("SELECT {upper}(s) FROM t")),
            format!("{name}(STRING) -> BYTES")
        );
        assert_eq!(
            call_shape(&format!("SELECT {upper}(b) FROM t")),
            format!("{name}(BYTES) -> BYTES")
        );
        assert_eq!(
            signature_lines(&format!("SELECT {upper}(flag) FROM t")),
            [
                format!("Signature: {upper}(BYTES)"),
                format!("Signature: {upper}(STRING)"),
            ]
        );
    }
}

#[test]
fn the_numeric_additions_keep_their_own_overload_sets() {
    assert_eq!(
        call_shape("SELECT IEEE_DIVIDE(i, i) FROM t"),
        "ieee_divide(FLOAT64, FLOAT64) -> FLOAT64"
    );
    assert_eq!(
        signature_lines("SELECT IEEE_DIVIDE(flag, 1) FROM t"),
        ["Signature: IEEE_DIVIDE(FLOAT64, FLOAT64)"]
    );
    assert_eq!(
        call_shape("SELECT CBRT(i) FROM t"),
        "cbrt(FLOAT64) -> FLOAT64"
    );
    assert_eq!(
        call_shape("SELECT CBRT(n) FROM t"),
        "cbrt(NUMERIC) -> NUMERIC"
    );
    assert_eq!(
        signature_lines("SELECT CBRT(flag) FROM t"),
        [
            "Signature: CBRT(FLOAT64)",
            "Signature: CBRT(NUMERIC)",
            "Signature: CBRT(BIGNUMERIC)",
        ]
    );
    assert_eq!(
        call_shape("SELECT BIT_COUNT(i) FROM t"),
        "bit_count(INT64) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT BIT_COUNT(b) FROM t"),
        "bit_count(BYTES) -> INT64"
    );
    assert_eq!(
        signature_lines("SELECT BIT_COUNT(flag) FROM t"),
        ["Signature: BIT_COUNT(INT64)", "Signature: BIT_COUNT(BYTES)"]
    );
    for name in ["csch", "sech", "coth"] {
        assert_eq!(
            call_shape(&format!("SELECT {}(f) FROM t", name.to_ascii_uppercase())),
            format!("{name}(FLOAT64) -> FLOAT64")
        );
    }
    assert_eq!(
        rejection("SELECT DEGREES(f) FROM t"),
        "Function not found: DEGREES"
    );
}

#[test]
fn the_array_family_binds_its_element_type_through_the_pairing_rule() {
    assert_eq!(
        call_shape("SELECT ARRAY_LENGTH(SPLIT(s)) FROM t"),
        "array_length(ARRAY<STRING>) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_REVERSE(SPLIT(s)) FROM t"),
        "array_reverse(ARRAY<STRING>) -> ARRAY<STRING>"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_FIRST(SPLIT(s)) FROM t"),
        "array_first(ARRAY<STRING>) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_LAST([1, 2]) FROM t"),
        "array_last(ARRAY<INT64>) -> INT64"
    );
    assert_eq!(
        rejection("SELECT ARRAY_LENGTH(flag) FROM t"),
        "No matching signature for function ARRAY_LENGTH\n  \
         Argument types: BOOL\n  \
         Signature: ARRAY_LENGTH(ARRAY<T1>)\n    \
         Argument 1: expected array type but found BOOL"
    );
    assert!(
        rejection("SELECT ARRAY_TO_STRING(flag, '-') FROM t")
            .contains("Unable to coerce type BOOL to expected type ARRAY<STRING>")
    );
}

#[test]
fn the_statistical_aggregates_put_their_decimal_rows_first() {
    assert_call_shapes(&[
        (
            "SELECT CORR(f, f) FROM t",
            "corr(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT COVAR_POP(n, n) FROM t",
            "covar_pop(NUMERIC, NUMERIC) -> FLOAT64",
        ),
        (
            "SELECT COVAR_SAMP(f, f) FROM t",
            "covar_samp(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT STDDEV_POP(f) FROM t",
            "stddev_pop(FLOAT64) -> FLOAT64",
        ),
        ("SELECT VAR_POP(n) FROM t", "var_pop(NUMERIC) -> FLOAT64"),
        ("SELECT VAR_SAMP(i) FROM t", "var_samp(FLOAT64) -> FLOAT64"),
        ("SELECT STDDEV(f) FROM t", "stddev_samp(FLOAT64) -> FLOAT64"),
        ("SELECT VARIANCE(f) FROM t", "var_samp(FLOAT64) -> FLOAT64"),
    ]);
    assert_eq!(
        signature_lines("SELECT CORR(flag, flag) FROM t"),
        [
            "Signature: CORR(NUMERIC, NUMERIC)",
            "Signature: CORR(BIGNUMERIC, BIGNUMERIC)",
            "Signature: CORR(FLOAT64, FLOAT64)",
        ]
    );
    assert_eq!(
        rejection("SELECT STDDEV(flag) FROM t"),
        "No matching signature for aggregate function STDDEV\n  \
         Argument types: BOOL\n  \
         Signature: STDDEV(NUMERIC)\n    \
         Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
         Signature: STDDEV(BIGNUMERIC)\n    \
         Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC\n  \
         Signature: STDDEV(FLOAT64)\n    \
         Argument 1: Unable to coerce type BOOL to expected type FLOAT64"
    );
}

#[test]
fn the_bitwise_aggregates_have_the_int64_row_alone() {
    for name in ["bit_and", "bit_or", "bit_xor"] {
        let upper = name.to_ascii_uppercase();
        assert_eq!(
            call_shape(&format!("SELECT {upper}(i) FROM t")),
            format!("{name}(INT64) -> INT64")
        );
        assert_eq!(
            rejection(&format!("SELECT {upper}(b) FROM t")),
            format!(
                "No matching signature for aggregate function {upper}\n  \
                 Argument types: BYTES\n  \
                 Signature: {upper}(INT64)\n    \
                 Argument 1: Unable to coerce type BYTES to expected type INT64"
            )
        );
    }
}

#[test]
fn format_preserves_arbitrary_arguments_and_positions_its_error() {
    assert_eq!(
        call_shape("SELECT FORMAT('%d %s %f', i, s, n) FROM t"),
        "format(STRING, INT64, STRING, NUMERIC) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT FORMAT(s, flag) FROM t"),
        "format(STRING, BOOL) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT FORMAT(NULL, flag) FROM t"),
        "format(STRING, BOOL) -> STRING"
    );
    analyzed("SELECT FORMAT('%t / %T', STRUCT(1 AS a), [1, 2])");
    analyzed("SELECT FORMAT('%p', j) FROM t");
    analyzed("SELECT FORMAT('%-10.3f', 1.0)");
    analyzed("SELECT FORMAT('%*.*f', 8, 2, f) FROM t");
    analyzed("SELECT FORMAT('%%')");

    assert_eq!(
        signature_lines("SELECT FORMAT(flag) FROM t"),
        vec!["Signature: FORMAT(STRING, [ANY, ...])"]
    );

    assert_upstream_errors(&[
        (
            "SELECT FORMAT('%d', 'a')",
            "ERROR: Invalid type for argument 2 to FORMAT; Expected INT64; Got STRING [at 1:8]",
        ),
        (
            "SELECT FORMAT('%d')",
            "ERROR: Too few arguments to FORMAT for pattern \"%d\"; Expected 2; Got 1 [at 1:8]",
        ),
        (
            "SELECT FORMAT('x', 1)",
            "ERROR: Too many arguments to FORMAT for pattern \"x\"; Expected 1; Got 2 [at 1:8]",
        ),
        (
            "SELECT FORMAT('%q', 1)",
            "ERROR: Invalid format specifier character \"q\" in FORMAT string: \"%q\" [at 1:8]",
        ),
        (
            "SELECT FORMAT('%')",
            "ERROR: Invalid FORMAT string: \"%\" [at 1:8]",
        ),
    ]);
}

#[test]
fn a_format_pattern_is_checked_whole_before_the_arity_and_the_arguments() {
    for (sql, expected) in [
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
            "Width 1048577 exceeds the maximum supported output width of FORMAT. Limit: 1048576",
        ),
        (
            "SELECT FORMAT('%1048577d%q', 1, 2)",
            "Width 1048577 exceeds the maximum supported output width of FORMAT. Limit: 1048576",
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
    ] {
        assert_eq!(rejection(sql), expected, "{sql}");
    }

    analyzed("SELECT FORMAT('%1048576d', 1)");
    for accepted in [
        "SELECT FORMAT('%.1075f', 1.0)",
        "SELECT FORMAT('%.1048577d', 1)",
        "SELECT FORMAT('%.1048577s', 'a')",
        "SELECT FORMAT('%.2147483647g', 1.0)",
        "SELECT FORMAT('%.99999999999999999999999999999999f', 1.0)",
        "SELECT FORMAT('%.f', 1.0)",
        "SELECT FORMAT('%.*f', 2, 1.0)",
    ] {
        analyzed(accepted);
    }
}

#[test]
fn greatest_and_least_take_one_templated_repeated_slot() {
    assert_eq!(
        call_shape("SELECT GREATEST(i, i) FROM t"),
        "greatest(INT64, INT64) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT LEAST(i, f) FROM t"),
        "least(FLOAT64, FLOAT64) -> FLOAT64"
    );
    assert_eq!(
        rejection("SELECT GREATEST([1], [2])"),
        "GREATEST is not defined for arguments of type ARRAY<INT64>"
    );
    assert_eq!(
        rejection("SELECT LEAST(1, [])"),
        "LEAST is not defined for arguments of type empty array"
    );
}

#[test]
fn min_and_max_share_the_registered_ordering_check_across_call_modes() {
    for (sql, want) in [
        (
            "SELECT MIN([])",
            "MIN is not defined for arguments of type empty array",
        ),
        (
            "SELECT MAX([]) OVER () FROM t",
            "MAX is not defined for arguments of type empty array",
        ),
    ] {
        assert_eq!(rejection(sql), want, "for `{sql}`");
    }
}

#[test]
fn an_explicitly_typed_literal_drops_the_literal_prefix_from_its_type() {
    super::assert_service_replies_with_evidence(
        &[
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
        ],
        "BigQuery dry-run replies cached by scripts/bq_oracle.py",
    );
}

#[test]
fn the_two_array_rows_carry_their_pre_resolution_constraint() {
    assert_eq!(
        call_shape("SELECT ARRAY_CONCAT([1], [2])"),
        "array_concat(ARRAY<INT64>, ARRAY<INT64>) -> ARRAY<INT64>"
    );
    assert_eq!(
        rejection("SELECT ARRAY_CONCAT([1], 2)"),
        "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type \
         but was literal INT64"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_IS_DISTINCT([1, 2])"),
        "array_is_distinct(ARRAY<INT64>) -> BOOL"
    );
    assert_eq!(
        rejection("SELECT ARRAY_IS_DISTINCT(1)"),
        "ARRAY_IS_DISTINCT cannot be used on non-array type INT64"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_IS_DISTINCT(NULL)"),
        "array_is_distinct(ARRAY<INT64>) -> BOOL"
    );
}

#[test]
fn array_is_distinct_carries_bigquerys_own_element_type_refusal() {
    for sql in [
        "SELECT ARRAY_IS_DISTINCT(['a'])",
        "SELECT ARRAY_IS_DISTINCT([TRUE])",
        "SELECT ARRAY_IS_DISTINCT([b'a'])",
        "SELECT ARRAY_IS_DISTINCT([NUMERIC '1'])",
        "SELECT ARRAY_IS_DISTINCT([DATE '2020-01-01'])",
    ] {
        analyzed(sql);
    }
    assert_eq!(
        rejection("SELECT ARRAY_IS_DISTINCT([STRUCT(1 AS x)])"),
        "Type ARRAY<STRUCT<x INT64>> is not supported by ARRAY_IS_DISTINCT function."
    );
    assert_eq!(
        rejection("SELECT ARRAY_IS_DISTINCT([STRUCT(1 AS `a b`)])"),
        "Type ARRAY<STRUCT<`a b` INT64>> is not supported by ARRAY_IS_DISTINCT function."
    );
    assert_eq!(
        rejection("SELECT ARRAY_IS_DISTINCT([j]) FROM t"),
        "ARRAY_IS_DISTINCT cannot be used on argument of type ARRAY<JSON> because the array's \
         element type does not support grouping"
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
        assert_eq!(
            rejection(typed_null),
            rejection(written),
            "`{typed_null}` and `{written}` must answer the same"
        );
    }
    assert_eq!(
        rejection("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS INT64))"),
        "ARRAY_IS_DISTINCT cannot be used on non-array type INT64"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<INT64>))"),
        "array_is_distinct(ARRAY<INT64>) -> BOOL"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_IS_DISTINCT(ERROR('x'))"),
        "array_is_distinct(ARRAY<INT64>) -> BOOL"
    );
    assert_eq!(
        rejection("SELECT ARRAY_CONCAT(ERROR('x'), [1])"),
        "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was NULL"
    );
    assert_eq!(
        rejection("SELECT ARRAY_CONCAT(NULL, [1])"),
        "The argument to ARRAY_CONCAT (or ARRAY_CONCAT_AGG) must be an array type but was NULL"
    );
}

#[test]
fn percentile_disc_argument_must_support_ordering() {
    assert_upstream_errors(&[
        (
            "SELECT PERCENTILE_DISC([1], 1) OVER () FROM t",
            "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
             does not [at 1:24]",
        ),
        (
            "SELECT PERCENTILE_DISC(STRUCT(1 AS x), 1) OVER () FROM t",
            "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type STRUCT<x INT64> \
             does not [at 1:24]",
        ),
        (
            "SELECT PERCENTILE_DISC(j, 1) OVER () FROM t",
            "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type JSON does not \
             [at 1:24]",
        ),
        (
            "SELECT PERCENTILE_DISC([1], 2) OVER () FROM t",
            "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
             does not [at 1:24]",
        ),
    ]);
    assert_eq!(
        call_shape("SELECT PERCENTILE_DISC(i, 1) OVER () FROM t"),
        "percentile_disc(INT64, FLOAT64) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT PERCENTILE_CONT(f, 1) OVER () FROM t"),
        "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64"
    );
    assert_eq!(
        rejection("SELECT PERCENTILE_DISC(i, 2) OVER () FROM t"),
        "Argument 2 to PERCENTILE_DISC must be between 0 and 1"
    );
}

#[test]
fn the_percentile_decimal_rows_constrain_all_or_last_not_any() {
    assert_eq!(
        call_shape("SELECT PERCENTILE_CONT(n, 0.5) OVER () FROM t"),
        "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64"
    );
    assert_eq!(
        call_shape("SELECT PERCENTILE_DISC(n, 0.5) OVER () FROM t"),
        "percentile_disc(NUMERIC, FLOAT64) -> NUMERIC"
    );
    assert_eq!(
        call_shape("SELECT PERCENTILE_CONT(n, CAST(1 AS NUMERIC)) OVER () FROM t"),
        "percentile_cont(NUMERIC, NUMERIC) -> NUMERIC"
    );
    assert_eq!(
        call_shape("SELECT PERCENTILE_DISC(s, CAST(1 AS NUMERIC)) OVER () FROM t"),
        "percentile_disc(STRING, NUMERIC) -> STRING"
    );
}

#[test]
fn the_trunc_family_checks_its_date_part_before_coercion() {
    assert_eq!(
        call_shape("SELECT DATE_TRUNC(DATE '2020-03-05', MONTH)"),
        "date_trunc(DATE, DATE_TIME_PART) -> DATE"
    );
    assert_eq!(
        rejection("SELECT DATE_TRUNC(DATE '2020-01-01', HOUR)"),
        "DATE_TRUNC does not support the HOUR date part"
    );
    assert_eq!(
        rejection("SELECT TIMESTAMP_TRUNC(DATE '2020-01-01', HOUR)"),
        "TIMESTAMP_TRUNC does not support the HOUR date part"
    );
    assert_eq!(
        call_shape("SELECT LAST_DAY(DATE '2020-01-01')"),
        "last_day(DATE) -> DATE"
    );
    assert_eq!(
        call_shape("SELECT LAST_DAY(DATE '2020-01-01', WEEK)"),
        "last_day(DATE, DATE_TIME_PART) -> DATE"
    );
    assert_eq!(
        rejection("SELECT LAST_DAY(DATE '2020-01-01', DAY)"),
        "LAST_DAY does not support the DAY date part"
    );
}

#[test]
fn the_diff_family_reads_its_date_part_from_the_third_argument() {
    assert_eq!(
        call_shape("SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', YEAR)"),
        "date_diff(DATE, DATE, DATE_TIME_PART) -> INT64"
    );
    assert_eq!(
        rejection("SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', HOUR)"),
        "DATE_DIFF does not support the HOUR date part when the argument is DATE type"
    );
    assert_eq!(
        rejection("SELECT TIMESTAMP_DIFF(ts, ts, YEAR) FROM temporal"),
        "TIMESTAMP_DIFF does not support the YEAR date part when the argument is TIMESTAMP type"
    );
    assert_eq!(
        call_shape("SELECT TIMESTAMP_TRUNC(ts, YEAR) FROM temporal"),
        "timestamp_trunc(TIMESTAMP, DATE_TIME_PART) -> TIMESTAMP"
    );
}

#[test]
fn a_diff_date_part_reads_an_untyped_null_as_int64() {
    for part in ["YEAR", "ISOWEEK", "WEEK(MONDAY)", "DAY"] {
        assert_eq!(
            call_shape(&format!("SELECT TIMESTAMP_DIFF(NULL, NULL, {part})")),
            "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
            "for {part}"
        );
    }
    assert_eq!(
        call_shape("SELECT TIMESTAMP_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)"),
        "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT DATETIME_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)"),
        "datetime_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64"
    );

    assert_eq!(
        rejection("SELECT TIMESTAMP_DIFF(TIMESTAMP '2020-01-01 00:00:00+00', NULL, YEAR)"),
        "TIMESTAMP_DIFF does not support the YEAR date part when the argument is TIMESTAMP type"
    );
    assert_eq!(
        rejection("SELECT TIMESTAMP_DIFF(ERROR('x'), NULL, YEAR)"),
        "TIMESTAMP_DIFF does not support the YEAR date part when the argument is TIMESTAMP type"
    );
    assert_eq!(
        rejection("SELECT TIMESTAMP_DIFF(NULL, NULL, NANOSECOND)"),
        "TIMESTAMP_DIFF does not support the NANOSECOND date part when the argument is NULL type"
    );
}

#[test]
fn the_add_sub_family_flattens_its_interval_argument() {
    assert_eq!(
        call_shape("SELECT DATE_ADD(DATE '2020-01-31', INTERVAL 1 MONTH)"),
        "date_add(DATE, INT64, DATE_TIME_PART) -> DATE"
    );
    assert_eq!(
        call_shape("SELECT TIMESTAMP_SUB(ts, INTERVAL 1 HOUR) FROM temporal"),
        "timestamp_sub(TIMESTAMP, INT64, DATE_TIME_PART) -> TIMESTAMP"
    );
    assert_eq!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 HOUR)"),
        "DATE_ADD does not support the HOUR date part when the argument is DATE type"
    );
    assert_eq!(
        rejection("SELECT TIMESTAMP_ADD(TIMESTAMP '2020-01-01 00:00:00+00', INTERVAL 1 MONTH)"),
        "TIMESTAMP_ADD does not support the MONTH date part when the argument is TIMESTAMP type"
    );
    assert_eq!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', 1)"),
        "Expected INTERVAL expression"
    );
    assert_eq!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 YEAR TO MONTH)"),
        "INTERVAL argument only support single date part field."
    );
    assert_eq!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', INTERVAL DATE '2020-01-01' DAY)"),
        "Interval value must be coercible to INT64 type"
    );
    assert_eq!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, 2)"),
        "No matching signature for function DATE_ADD for argument types: DATE, \
         INTERVAL INT64 DATE_TIME_PART, INT64\n  \
         Signature: DATE_ADD(DATE, INTERVAL INT64 DATE_TIME_PART)\n    \
         Signature accepts at most 3 arguments, found 4 arguments\n  \
         Signature: DATE_ADD(DATETIME, INTERVAL INT64 DATE_TIME_PART)\n    \
         Signature accepts at most 3 arguments, found 4 arguments\n  \
         Signature: DATE_ADD(TIMESTAMP, INTERVAL INT64 DATE_TIME_PART)\n    \
         Signature accepts at most 3 arguments, found 4 arguments"
    );
    assert!(
        rejection("SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, x => 1)").starts_with(
            "No matching signature for function DATE_ADD for argument types: DATE, \
             INTERVAL INT64 DATE_TIME_PART, INT64\n"
        ),
        "a name written beside the flattened interval does not label a flattened argument"
    );
    assert_eq!(
        call_shape("SELECT TIME_ADD(tm, INTERVAL 1 HOUR) FROM temporal"),
        "time_add(TIME, INT64, DATE_TIME_PART) -> TIME"
    );
    assert_eq!(
        rejection("SELECT TIME_ADD(tm, INTERVAL 1 DAY) FROM temporal"),
        "TIME_ADD does not support the DAY date part"
    );
}

#[test]
fn a_date_part_argument_is_a_name_and_not_an_expression() {
    assert_eq!(
        rejection("SELECT DATE_TRUNC(DATE '2020-01-01', BOGUS)"),
        "A valid date part name is required but found BOGUS"
    );
    assert_eq!(
        rejection("SELECT DATE_TRUNC(d, i) FROM temporal"),
        "A valid date part name is required but found i"
    );
}

#[test]
fn named_arguments_bind_and_materialize_their_defaults() {
    assert_eq!(
        call_shape("SELECT PARSE_JSON('{}')"),
        "parse_json(STRING, STRING) -> JSON"
    );
    assert_eq!(
        call_shape("SELECT PARSE_JSON('{}', wide_number_mode => 'round')"),
        "parse_json(STRING, STRING) -> JSON"
    );
    assert_eq!(
        call_shape("SELECT TO_JSON(1)"),
        "to_json(INT64, BOOL) -> JSON"
    );
    assert_eq!(
        call_shape("SELECT TO_JSON(1, stringify_wide_numbers => true)"),
        "to_json(INT64, BOOL) -> JSON"
    );
    assert_eq!(
        call_shape("SELECT MAKE_INTERVAL(second => 1, year => 2)"),
        "make_interval(INT64, INT64, INT64, INT64, INT64, INT64) -> INTERVAL"
    );
    assert_eq!(
        call_shape("SELECT CONTAINS_SUBSTR('abc', 'b')"),
        "contains_substr(STRING, STRING, STRING) -> BOOL"
    );
    assert_eq!(
        call_shape("SELECT CONTAINS_SUBSTR('abc', 'b', json_scope => 'JSON_VALUES')"),
        "contains_substr(STRING, STRING, STRING) -> BOOL"
    );
    assert_eq!(
        call_shape("SELECT EDIT_DISTANCE('kitten', 'sitting')"),
        "edit_distance(STRING, STRING) -> INT64",
        "EDIT_DISTANCE's named-only tail has no registered default, so the call stays 2 arguments"
    );
    assert_eq!(
        call_shape("SELECT EDIT_DISTANCE('abcdefg', 'a', max_distance => 2)"),
        "edit_distance(STRING, STRING, INT64) -> INT64"
    );
    assert_eq!(
        call_shape("SELECT EDIT_DISTANCE(b'ab', b'cd', max_distance => NULL)"),
        "edit_distance(BYTES, BYTES, INT64) -> INT64"
    );
    assert_rejections(&[
        (
            "SELECT PARSE_JSON('{}', 'exact')",
            "No matching signature for function PARSE_JSON\n  \
             Argument types: STRING, STRING\n  \
             Signature: PARSE_JSON(STRING, [wide_number_mode => STRING])\n    \
             Positional argument at 2 is invalid because argument `wide_number_mode` can only be \
             referred to by name",
        ),
        (
            "SELECT TO_JSON(1, false)",
            "No matching signature for function TO_JSON\n  \
             Argument types: INT64, BOOL\n  \
             Signature: TO_JSON(T1, [stringify_wide_numbers => BOOL])\n    \
             Positional argument at 2 is invalid because argument `stringify_wide_numbers` can \
             only be referred to by name",
        ),
        (
            "SELECT CONTAINS_SUBSTR('a', 'a', 'JSON_VALUES')",
            "No matching signature for function DREMELGOOGLESQL:CONTAINS_SUBSTR\n  \
             Argument types: STRING, STRING, STRING\n  \
             Signature: CONTAINS_SUBSTR(ANY, STRING, [json_scope => STRING])\n    \
             Positional argument at 3 is invalid because argument `json_scope` can only be \
             referred to by name",
        ),
        (
            "SELECT EDIT_DISTANCE('a', 'b', 2)",
            "No matching signature for function EDIT_DISTANCE\n  \
             Argument types: STRING, STRING, INT64\n  \
             Signature: EDIT_DISTANCE(STRING, STRING, [max_distance => INT64])\n    \
             Positional argument at 3 is invalid because argument `max_distance` can only be \
             referred to by name\n  \
             Signature: EDIT_DISTANCE(BYTES, BYTES, [max_distance => INT64])\n    \
             Positional argument at 3 is invalid because argument `max_distance` can only be \
             referred to by name",
        ),
    ]);
}

#[test]
fn the_justify_family_takes_one_interval_row_each() {
    assert_call_shapes(&[
        (
            "SELECT JUSTIFY_DAYS(INTERVAL 30 DAY)",
            "justify_days(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_HOURS(INTERVAL 30 HOUR)",
            "justify_hours(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_INTERVAL(INTERVAL 30 DAY)",
            "justify_interval(INTERVAL) -> INTERVAL",
        ),
        (
            "SELECT JUSTIFY_DAYS(NULL)",
            "justify_days(INTERVAL) -> INTERVAL",
        ),
    ]);
    assert_rejections(&[
        (
            "SELECT JUSTIFY_DAYS(1)",
            "No matching signature for function JUSTIFY_DAYS\n  \
             Argument types: INT64\n  \
             Signature: JUSTIFY_DAYS(INTERVAL)\n    \
             Argument 1: Unable to coerce type INT64 to expected type INTERVAL",
        ),
        (
            "SELECT JUSTIFY_HOURS()",
            "No matching signature for function JUSTIFY_HOURS with no arguments\n  \
             Signature: JUSTIFY_HOURS(INTERVAL)\n    \
             Signature requires at least 1 argument, found 0 arguments",
        ),
        (
            "SELECT JUSTIFY_INTERVAL(INTERVAL 1 DAY, INTERVAL 1 DAY)",
            "No matching signature for function JUSTIFY_INTERVAL\n  \
             Argument types: INTERVAL, INTERVAL\n  \
             Signature: JUSTIFY_INTERVAL(INTERVAL)\n    \
             Signature accepts at most 1 argument, found 2 arguments",
        ),
        (
            "SELECT SAFE.JUSTIFY_DAYS(INTERVAL 1 DAY)",
            "SAFE with function justify_days is not supported.",
        ),
    ]);
}

#[test]
fn json_extract_string_array_carries_the_string_row_and_the_json_one() {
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
    assert_rejections(&[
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
    ]);
}

#[test]
fn the_safe_prefix_verdict_for_the_json_family_and_string_is_read_per_overload() {
    const PER_SIGNATURE: &str = "the service answers SAFE per *signature*, so a name whose \
         overloads it disagrees about gets its verdict twice";
    for sql in [
        "SELECT SAFE.JSON_EXTRACT_STRING_ARRAY(JSON '[\"a\"]')",
        "SELECT SAFE.JSON_VALUE_ARRAY(JSON '[1]')",
        "SELECT SAFE.JSON_EXTRACT_ARRAY(JSON '[1]')",
        "SELECT SAFE.JSON_QUERY_ARRAY(JSON '[1]')",
        "SELECT SAFE.JSON_VALUE(JSON '1')",
        "SELECT SAFE.JSON_VALUE(CAST(NULL AS JSON), '$.a')",
        "SELECT SAFE.JSON_EXTRACT_SCALAR(JSON '1')",
        "SELECT SAFE.JSON_EXTRACT(JSON '1', '$')",
        "SELECT SAFE.JSON_QUERY(JSON '1', '$')",
        "SELECT SAFE.INT64(JSON '1')",
        "SELECT SAFE.BOOL(JSON 'true')",
        "SELECT SAFE.FLOAT64(JSON '1.0')",
        "SELECT SAFE.STRING(JSON '\"a\"')",
        "SELECT SAFE.STRING(TIMESTAMP '2020-01-01 00:00:00')",
        "SELECT SAFE.PARSE_JSON('1')",
        "SELECT SAFE.RANGE_BUCKET(1, [1, 2])",
        "SELECT SAFE.COLLATE('a', '')",
        "SELECT SAFE.FORMAT('%d', 1)",
    ] {
        analyzed(sql);
    }
    for (sql, refused) in [
        (
            "SELECT SAFE.JSON_EXTRACT_STRING_ARRAY('[\"a\"]')",
            "json_extract_string_array",
        ),
        ("SELECT SAFE.JSON_VALUE_ARRAY('[1]')", "json_value_array"),
        (
            "SELECT SAFE.JSON_EXTRACT_ARRAY('[1]')",
            "json_extract_array",
        ),
        ("SELECT SAFE.JSON_QUERY_ARRAY('[1]')", "json_query_array"),
        ("SELECT SAFE.JSON_VALUE('{\"a\":1}', '$.a')", "json_value"),
        (
            "SELECT SAFE.JSON_EXTRACT_SCALAR('1')",
            "json_extract_scalar",
        ),
        (
            "SELECT SAFE.JSON_EXTRACT('{\"a\":1}', '$.a')",
            "json_extract",
        ),
        ("SELECT SAFE.JSON_QUERY('{\"a\":1}', '$.a')", "json_query"),
        (
            "SELECT SAFE.JSON_VALUE(CAST(NULL AS STRING), '$.a')",
            "json_value",
        ),
        ("SELECT SAFE.JSON_VALUE(NULL, '$.a')", "json_value"),
        ("SELECT SAFE.STRING(DATE '2020-01-01')", "string"),
        ("SELECT SAFE.STRING(TIME '12:00:00')", "string"),
        (
            "SELECT SAFE.STRING(DATETIME '2020-01-01 00:00:00')",
            "string",
        ),
    ] {
        assert_eq!(
            rejection(sql),
            format!("SAFE with function {refused} is not supported."),
            "the STRING overload is refused where the same name's JSON one above is accepted \
             — dry runs against bigquerytest-503519, 2026-08-19.\n{PER_SIGNATURE}"
        );
    }
    for (sql, refused) in [
        ("SELECT SAFE.JSON_TYPE(JSON '1')", "json_type"),
        ("SELECT SAFE.LAX_INT64(JSON '1')", "lax_int64"),
        ("SELECT SAFE.LAX_BOOL(JSON 'true')", "lax_bool"),
        ("SELECT SAFE.LAX_STRING(JSON '\"a\"')", "lax_string"),
        ("SELECT SAFE.LAX_FLOAT64(JSON '1.0')", "lax_float64"),
        ("SELECT SAFE.TO_JSON(1)", "to_json"),
        ("SELECT SAFE.TO_JSON_STRING(1)", "to_json_string"),
    ] {
        assert_eq!(
            rejection(sql),
            format!("SAFE with function {refused} is not supported."),
            "the service refuses `{sql}` in exactly these words (dry runs 2026-08-04)"
        );
    }
}

#[test]
fn google_sql_names_bigquery_does_not_register_are_function_not_found() {
    for (sql, name) in [
        ("SELECT NO_SUCH_FUNC(1)", "NO_SUCH_FUNC"),
        ("SELECT RADIANS(360)", "RADIANS"),
        ("SELECT DEGREES(1.0)", "DEGREES"),
        ("SELECT UCASE('a')", "UCASE"),
        ("SELECT DOUBLE(JSON '1')", "DOUBLE"),
        ("SELECT REGEXP_MATCH('abc', 'b')", "REGEXP_MATCH"),
        ("SELECT BIT_CAST_TO_INT64(1)", "BIT_CAST_TO_INT64"),
        ("SELECT BIT_CAST_TO_UINT32(1)", "BIT_CAST_TO_UINT32"),
        ("SELECT NULLIFERROR(1)", "NULLIFERROR"),
        ("SELECT ADD_MONTHS(DATE '2020-01-01', 1)", "ADD_MONTHS"),
        ("SELECT NEXT_DAY(DATE '2020-01-01', 'MONDAY')", "NEXT_DAY"),
        (
            "SELECT MONTHS_BETWEEN(DATE '2020-03-01', DATE '2020-01-01')",
            "MONTHS_BETWEEN",
        ),
        ("SELECT ZSTD_COMPRESS('a')", "ZSTD_COMPRESS"),
        (
            "SELECT ZSTD_DECOMPRESS_TO_STRING(b'x')",
            "ZSTD_DECOMPRESS_TO_STRING",
        ),
        (
            "SELECT TO_SECONDS_INTERVAL(INTERVAL 1 DAY)",
            "TO_SECONDS_INTERVAL",
        ),
        ("SELECT SPLIT_SUBSTR('a', 'b', 1)", "SPLIT_SUBSTR"),
        ("SELECT INT64_ARRAY(JSON '[1]')", "INT64_ARRAY"),
        ("SELECT STRING_ARRAY(JSON '[\"a\"]')", "STRING_ARRAY"),
    ] {
        assert_eq!(
            rejection(sql),
            format!("Function not found: {name}"),
            "{sql}"
        );
    }
    assert_eq!(
        rejection("SELECT INT32(JSON '1')"),
        "Function not found: INT32; Did you mean int64?"
    );
    assert_eq!(
        rejection("SELECT IFERROR(1, 2)"),
        "Function not found: IFERROR; Did you mean error?"
    );
    assert!(rejection("SELECT LCASE('A')").starts_with("Function not found: LCASE"));
}

#[test]
fn an_unknown_bigquery_function_uses_the_measured_catalog_and_suggestions() {
    #[rustfmt::skip]
    assert_rejections(&[
        ("SELECT SUMM(1)", "Function not found: SUMM; Did you mean sum?"),
        ("SELECT sUmM(1)", "Function not found: sUmM; Did you mean sum?"),
        (
            "SELECT ARRAY_LENGTHX([1])",
            "Function not found: ARRAY_LENGTHX; Did you mean array_length?",
        ),
        ("SELECT totally_unknown_fn(1)", "Function not found: totally_unknown_fn"),
        ("SELECT SUMM(1) @{k=1}", "Function not found: SUMM; Did you mean sum?"),
        ("SELECT SAFE.SUMM(1)", "Function not found: SUMM; Did you mean SAFE.sum?"),
        (
            "SELECT safe.ARRAY_LENGTHX([1])",
            "Function not found: ARRAY_LENGTHX; Did you mean safe.array_length?",
        ),
        ("SELECT `not fn`(1)", "Function not found: `not fn`"),
        ("SELECT `a.b`(1)", "Function not found: `a.b`"),
        (
            "SELECT SUMM(1) @{k=1} OVER () FROM UNNEST([1])",
            "Function not found: SUMM; Did you mean sum?",
        ),
    ]);
    assert!(
        rejection("SELECT LCASE('a') OVER () FROM UNNEST([1])")
            .starts_with("Function not found: LCASE; Did you mean ")
    );
}

#[test]
fn the_two_names_whose_calls_only_analysis_reaches_resolve_to_their_own_result_types() {
    assert_eq!(
        call_shape("SELECT ST_AREA(ST_GEOGPOINT(1, 2))"),
        "st_area(GEOGRAPHY) -> FLOAT64"
    );
    assert_eq!(
        call_shape("SELECT HLL_COUNT.INIT(x) FROM UNNEST([1]) x"),
        "hll_count.init(INT64) -> BYTES"
    );
}

#[test]
fn array_and_string_aggregate_signatures_are_exact() {
    assert_eq!(
        call_shape("SELECT ARRAY_AGG(x) FROM UNNEST([1, 2]) x"),
        "array_agg(INT64) -> ARRAY<INT64>"
    );
    assert_eq!(
        call_shape("SELECT STRING_AGG(x) FROM UNNEST(['a']) x"),
        "string_agg(STRING) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT STRING_AGG(x, '|') FROM UNNEST(['a']) x"),
        "string_agg(STRING, STRING) -> STRING"
    );
    assert_eq!(
        call_shape("SELECT ARRAY_CONCAT_AGG(x) FROM (SELECT [1] x UNION ALL SELECT [2])"),
        "array_concat_agg(ARRAY<INT64>) -> ARRAY<INT64>"
    );
    assert_eq!(
        rejection("SELECT ARRAY_AGG([x]) FROM UNNEST([1]) x"),
        "The argument to ARRAY_AGG must not be an array type but was ARRAY<INT64>"
    );
    assert_eq!(
        rejection("SELECT STRING_AGG(x, x) FROM UNNEST(['a']) x"),
        "Argument 2 to STRING_AGG must be a literal or query parameter"
    );
}

#[test]
fn the_approx_top_family_computes_its_struct_result_from_both_arguments() {
    assert_call_shapes(&[
        (
            "SELECT APPROX_QUANTILES(i, 2) FROM t",
            "approx_quantiles(INT64, INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT APPROX_QUANTILES(NULL, 2) FROM t",
            "approx_quantiles(INT64, INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT APPROX_TOP_COUNT(s, 2) FROM t",
            "approx_top_count(STRING, INT64) -> ARRAY<STRUCT<value STRING, count INT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, i, 2) FROM t",
            "approx_top_sum(STRING, INT64, INT64) -> ARRAY<STRUCT<value STRING, sum INT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, f, 2) FROM t",
            "approx_top_sum(STRING, FLOAT64, INT64) -> ARRAY<STRUCT<value STRING, sum FLOAT64>>",
        ),
        (
            "SELECT APPROX_TOP_SUM(s, n, 2) FROM t",
            "approx_top_sum(STRING, NUMERIC, INT64) -> ARRAY<STRUCT<value STRING, sum NUMERIC>>",
        ),
    ]);
    assert_eq!(
        rejection("SELECT APPROX_TOP_SUM(i, s, 1) FROM t"),
        "No matching signature for aggregate function APPROX_TOP_SUM\n  \
         Argument types: INT64, STRING, INT64\n  \
         Signature: APPROX_TOP_SUM(T1, INT64, INT64)\n    \
         Argument 2: Unable to coerce type STRING to expected type INT64\n  \
         Signature: APPROX_TOP_SUM(T1, FLOAT64, INT64)\n    \
         Argument 2: Unable to coerce type STRING to expected type FLOAT64\n  \
         Signature: APPROX_TOP_SUM(T1, NUMERIC, INT64)\n    \
         Argument 2: Unable to coerce type STRING to expected type NUMERIC\n  \
         Signature: APPROX_TOP_SUM(T1, BIGNUMERIC, INT64)\n    \
         Argument 2: Unable to coerce type STRING to expected type BIGNUMERIC",
        "the listing shows four signatures with no UINT64 row, matching BigQuery"
    );
}

#[test]
fn the_approx_top_family_keeps_bigquerys_count_argument_gates() {
    for (sql, want) in [
        (
            "SELECT APPROX_QUANTILES(i, 0) FROM t",
            "ERROR: Argument 2 to APPROX_QUANTILES must be at least 1 [at 1:28]",
        ),
        (
            "SELECT APPROX_QUANTILES(i, i) FROM t",
            "ERROR: Argument 2 to APPROX_QUANTILES must be a literal or query parameter \
             [at 1:28]",
        ),
        (
            "SELECT APPROX_QUANTILES(i, NULL) FROM t",
            "ERROR: Argument 2 to APPROX_QUANTILES must be non-NULL [at 1:28]",
        ),
        (
            "SELECT APPROX_TOP_SUM(i, i, 0) FROM t",
            "ERROR: Argument 3 to APPROX_TOP_SUM must be at least 1 [at 1:29]",
        ),
        (
            "SELECT APPROX_QUANTILES(STRUCT(1 AS a), 2) FROM t",
            "ERROR: Argument 1 to APPROX_QUANTILES must support ordering; \
             Type STRUCT<a INT64> does not [at 1:25]",
        ),
        (
            "SELECT APPROX_TOP_COUNT(j, 1) FROM t",
            "ERROR: Argument 1 to APPROX_TOP_COUNT must support grouping; Type JSON does not \
             [at 1:25]",
        ),
    ] {
        assert_eq!(
            upstream_error(sql),
            want,
            "the runtime cap of 100000 is not an analyzer gate: \
             `APPROX_QUANTILES(x, 100001)` dry-runs clean"
        );
    }
    analyzed("SELECT APPROX_QUANTILES(i, 100001) FROM t");
    assert_eq!(
        rejection("SELECT APPROX_QUANTILES([i], 2) FROM t"),
        "No matching signature for aggregate function APPROX_QUANTILES\n  \
         Argument types: ARRAY<INT64>, INT64\n  \
         Signature: APPROX_QUANTILES(T1, INT64)\n    \
         <array<T1>> is inferred to be array of array, which is not supported",
        "signature inference speaks before the ordering constraint; the live service's answer \
         to `SELECT APPROX_QUANTILES(s, 2) FROM (SELECT [1] AS s)` (dry run 2026-08-08)"
    );
}

#[test]
fn round_takes_a_rounding_mode_only_as_a_string_literal() {
    assert_eq!(
        call_shape("SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')"),
        "round(NUMERIC, INT64, ROUNDING_MODE) -> NUMERIC"
    );
    assert_eq!(
        call_shape("SELECT ROUND(BIGNUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')"),
        "round(BIGNUMERIC, INT64, ROUNDING_MODE) -> BIGNUMERIC"
    );
    for (sql, number) in [
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')",
            1,
        ),
        ("SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')", 2),
    ] {
        let dump = analyzed(sql).debug_string();
        assert!(
            dump.contains(&format!("Literal(Enum({number})) [ROUNDING_MODE]")),
            "{sql} folds its mode to the number the proto declares for that name:\n{dump}"
        );
    }
    analyzed("SELECT ROUND(NUMERIC '1.5', 0, NULL)");
    analyzed("SELECT ROUND(NUMERIC '1.5', NULL, 'ROUND_HALF_EVEN')");
    analyzed("SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')");

    assert_eq!(
        rejection("SELECT CAST('ROUND_HALF_EVEN' AS ROUNDING_MODE)"),
        "Type not found: ROUNDING_MODE",
        "the service has the signature and not the type name (dry runs 2026-08-10)"
    );
    for (sql, argument) in [
        ("SELECT ROUND(NUMERIC '1.5', 0, s) FROM t", "STRING"),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, b'ROUND_HALF_EVEN')",
            "BYTES",
        ),
        ("SELECT ROUND(NUMERIC '1.5', 0, 1)", "INT64"),
    ] {
        let listing = rejection(sql);
        assert!(
            listing.contains(&format!(
                "Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)\n    Argument 3: Unable to \
                 coerce type {argument} to expected type ROUNDING_MODE"
            )),
            "{sql}: only a STRING *literal* reaches the enum (dry runs 2026-08-10):\n{listing}"
        );
    }
    let float_first = rejection("SELECT ROUND(1.5, 0, 'ROUND_HALF_EVEN')");
    assert!(
        float_first.ends_with(
            "Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)\n    At least one argument must \
             have NUMERIC type\n  Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)\n    At \
             least one argument must have BigNumeric type"
        ),
        "a FLOAT64 first argument reaches neither three-argument signature:\n{float_first}"
    );

    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'NOT_A_MODE')",
                r#"Could not cast literal "NOT_A_MODE" to type ROUNDING_MODE at [1:32]"#,
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUNDING_MODE_UNSPECIFIED')",
                r#"Could not cast literal "ROUNDING_MODE_UNSPECIFIED" to type ROUNDING_MODE at [1:32]"#,
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVE')",
                "Could not cast literal \"ROUND_HALF_EVE\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'round_half_even')",
                "Could not cast literal \"round_half_even\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? (Note: ENUM values are case sensitive) at [1:32]",
            ),
            (
                "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'NOT_A_MODE')",
                r#"Could not cast literal "NOT_A_MODE" to type ROUNDING_MODE at [1:37]"#,
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_')",
                "Could not cast literal \"ROUND_HALF_\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF')",
                r#"Could not cast literal "ROUND_HALF" to type ROUNDING_MODE at [1:32]"#,
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY')",
                "Could not cast literal \"ROUND_HALF_AWAY\" to type ROUNDING_MODE; Did you mean \
             'ROUND_HALF_EVEN'? at [1:32]",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERD')",
                "Could not cast literal \"ROUND_HALF_AWAY_FROM_ZERD\" to type ROUNDING_MODE; Did you \
             mean 'ROUND_HALF_AWAY_FROM_ZERO'? at [1:32]",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, '')",
                r#"Could not cast literal "" to type ROUNDING_MODE at [1:32]"#,
            ),
        ],
        "each answered its own sentence on the live service, 2026-08-10; the sentence is \
         positioned at the *argument*, and only the valid values are suggested from",
        reply::service,
    );
}

#[test]
fn max_by_and_min_by_pair_an_unconstrained_value_with_an_orderable_key() {
    for (sql, want) in [
        (
            "SELECT MAX_BY(s, i) FROM t",
            "max_by(STRING, INT64) -> STRING",
        ),
        ("SELECT MAX_BY(j, i) FROM t", "max_by(JSON, INT64) -> JSON"),
        (
            "SELECT MIN_BY(s, i) FROM t",
            "min_by(STRING, INT64) -> STRING",
        ),
        (
            "SELECT MAX_BY(i, s) FROM t",
            "max_by(INT64, STRING) -> INT64",
        ),
        (
            "SELECT MAX_BY(i, NULL) FROM t",
            "max_by(INT64, INT64) -> INT64",
        ),
        (
            "SELECT MAX_BY(NULL, i) FROM t",
            "max_by(INT64, INT64) -> INT64",
        ),
    ] {
        assert_eq!(call_shape(sql), want, "{sql}");
    }
}

#[test]
fn max_by_and_min_by_reject_a_key_of_a_type_that_does_not_order() {
    assert_upstream_errors(&[
        (
            "SELECT MAX_BY(x, s) FROM UNNEST([STRUCT(1 AS x, STRUCT(1 AS a) AS s)])",
            "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
             Type STRUCT<a INT64> does not [at 1:18]",
        ),
        (
            "SELECT MAX_BY(x, a) FROM UNNEST([STRUCT(1 AS x, [1] AS a)])",
            "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
             Type ARRAY<INT64> does not [at 1:18]",
        ),
        (
            "SELECT MAX_BY(x, j) FROM UNNEST([STRUCT(1 AS x, JSON '1' AS j)])",
            "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
             Type JSON does not [at 1:18]",
        ),
        (
            "SELECT MAX_BY(x, g) FROM UNNEST([STRUCT(1 AS x, ST_GEOGPOINT(0, 0) AS g)])",
            "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
             Type GEOGRAPHY does not [at 1:18]",
        ),
        (
            "SELECT MAX_BY(DISTINCT x, s) FROM UNNEST([STRUCT(1 AS x, STRUCT(1 AS a) AS s)])",
            "ERROR: Argument 2 to BIGQUERYGOOGLESQL:MAX_BY must support ordering; \
             Type STRUCT<a INT64> does not [at 1:27]",
        ),
    ]);
}

#[test]
fn max_by_and_min_by_list_one_two_argument_signature() {
    assert_upstream_errors(&[
        (
            "SELECT MAX_BY(x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
             Argument types: INT64\n  Signature: MAX_BY(T1, T2)\n    \
             Signature requires at least 2 arguments, found 1 argument [at 1:8]",
        ),
        (
            "SELECT MAX_BY(x, y, x) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
             Argument types: INT64, INT64, INT64\n  Signature: MAX_BY(T1, T2)\n    \
             Signature accepts at most 2 arguments, found 3 arguments [at 1:8]",
        ),
        (
            "SELECT MAX_BY() FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY \
             with no arguments\n  Signature: MAX_BY(T1, T2)\n    \
             Signature requires at least 2 arguments, found 0 arguments [at 1:8]",
        ),
        (
            "SELECT MAX_BY(value => x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "ERROR: No matching signature for aggregate function BIGQUERYGOOGLESQL:MAX_BY\n  \
             Argument types: value => INT64, INT64\n  Signature: MAX_BY(T1, T2)\n    \
             Named argument `value` does not exist in signature [at 1:8]",
        ),
        (
            "SELECT MAXBY(x, y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "ERROR: Function not found: MAXBY; Did you mean max_by? [at 1:8]",
        ),
    ]);
}

#[test]
fn no_registered_builtin_name_is_reported_as_not_found() {
    for builtin in bigquerysql::BuiltinFunction::ALL {
        let name = builtin.name();
        if name.starts_with('$') {
            continue;
        }
        let sql = format!("SELECT {name}()");
        if let Err(error) = analyze(&sql, &catalog()) {
            let rendered = error.to_string();
            assert!(
                !rendered.starts_with("Function not found"),
                "{sql}: {rendered}"
            );
        }
    }
}
