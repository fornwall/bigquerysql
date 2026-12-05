use super::{ACCEPTED_OUTRIGHT, assert_replies_against, assert_service_replies, message};
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::resolved::{BuiltinFunction, Function};
use bigquerysql::{
    AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Type, analyze, resolved as r,
};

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

/// The first call `sql` projects, aggregates or windows, as `name(argument types) -> type`.
fn call_shape(sql: &str) -> String {
    fn shape(function: &Function, args: &[r::Expr], ty: &Type) -> String {
        let args: Vec<String> = args.iter().map(|a| a.ty().to_string()).collect();
        format!("{function}({}) -> {ty}", args.join(", "))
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
    let r::Statement::Query(query) = &stmt else {
        panic!("`{sql}` is not a query");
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
        .unwrap_or_else(|| panic!("no function call in `{sql}`"))
}

#[track_caller]
fn assert_call_shapes(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(call_shape(sql), *want, "for `{sql}`");
    }
}

fn output_types(sql: &str) -> Vec<String> {
    let r::Statement::Query(query) = analyzed(sql) else {
        panic!("`{sql}` is not a query");
    };
    query
        .output_columns
        .iter()
        .map(|column| column.column.ty.to_string())
        .collect()
}

/// The arguments and concrete signature of the first call to `builtin` in `statement`.
fn builtin_call(
    statement: &r::Statement,
    builtin: BuiltinFunction,
) -> (&[r::Expr], Vec<r::SignatureArgument>) {
    Node::Statement(statement)
        .descendants()
        .find_map(|node| match node.as_expr()? {
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                signature,
                ..
            } if *function == builtin => Some((args.as_slice(), signature.arguments(args))),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no call to {builtin:?}"))
}

/// The values of `args`, each of which must be an untyped literal.
fn literal_values(args: &[r::Expr]) -> Vec<r::Value> {
    args.iter()
        .map(|arg| match arg {
            r::Expr::Literal {
                value,
                has_explicit_type: false,
                ..
            } => value.clone(),
            other => panic!("not an untyped literal: {other:?}"),
        })
        .collect()
}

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
fn the_numeric_additions_keep_their_own_overload_sets() {
    assert_call_shapes(&[
        (
            "SELECT IEEE_DIVIDE(i, i) FROM t",
            "ieee_divide(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        ("SELECT CBRT(i) FROM t", "cbrt(FLOAT64) -> FLOAT64"),
        ("SELECT CBRT(n) FROM t", "cbrt(NUMERIC) -> NUMERIC"),
        ("SELECT BIT_COUNT(i) FROM t", "bit_count(INT64) -> INT64"),
        ("SELECT BIT_COUNT(b) FROM t", "bit_count(BYTES) -> INT64"),
        ("SELECT CSCH(f) FROM t", "csch(FLOAT64) -> FLOAT64"),
        ("SELECT SECH(f) FROM t", "sech(FLOAT64) -> FLOAT64"),
        ("SELECT COTH(f) FROM t", "coth(FLOAT64) -> FLOAT64"),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT IEEE_DIVIDE(flag, 1) FROM t",
                "No matching signature for function IEEE_DIVIDE\n  \
                 Argument types: BOOL, INT64\n  \
                 Signature: IEEE_DIVIDE(FLOAT64, FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
            (
                "SELECT CBRT(flag) FROM t",
                "No matching signature for function CBRT\n  Argument types: BOOL\n  \
                 Signature: CBRT(FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64\n  \
                 Signature: CBRT(NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: CBRT(BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC",
            ),
            (
                "SELECT BIT_COUNT(flag) FROM t",
                "No matching signature for function BIT_COUNT\n  Argument types: BOOL\n  \
                 Signature: BIT_COUNT(INT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type INT64\n  \
                 Signature: BIT_COUNT(BYTES)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BYTES",
            ),
        ],
        message,
    );
}

#[test]
fn the_array_family_binds_its_element_type_through_the_pairing_rule() {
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
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT CORR(flag, flag) FROM t",
                "No matching signature for aggregate function CORR\n  \
                 Argument types: BOOL, BOOL\n  \
                 Signature: CORR(NUMERIC, NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: CORR(BIGNUMERIC, BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC\n  \
                 Signature: CORR(FLOAT64, FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
            (
                "SELECT STDDEV(flag) FROM t",
                "No matching signature for aggregate function STDDEV\n  \
                 Argument types: BOOL\n  \
                 Signature: STDDEV(NUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type NUMERIC\n  \
                 Signature: STDDEV(BIGNUMERIC)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type BIGNUMERIC\n  \
                 Signature: STDDEV(FLOAT64)\n    \
                 Argument 1: Unable to coerce type BOOL to expected type FLOAT64",
            ),
        ],
        message,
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
        assert_replies_against(
            &catalog(),
            &[(
                format!("SELECT {upper}(b) FROM t"),
                format!(
                    "No matching signature for aggregate function {upper}\n  \
                     Argument types: BYTES\n  \
                     Signature: {upper}(INT64)\n    \
                     Argument 1: Unable to coerce type BYTES to expected type INT64"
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
fn a_format_pattern_is_checked_whole_before_the_arity_and_the_arguments() {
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
fn greatest_and_least_take_one_templated_repeated_slot() {
    assert_call_shapes(&[
        (
            "SELECT GREATEST(i, i) FROM t",
            "greatest(INT64, INT64) -> INT64",
        ),
        (
            "SELECT LEAST(i, f) FROM t",
            "least(FLOAT64, FLOAT64) -> FLOAT64",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT GREATEST([1], [2])",
                "GREATEST is not defined for arguments of type ARRAY<INT64>",
            ),
            (
                "SELECT LEAST(1, [])",
                "LEAST is not defined for arguments of type empty array",
            ),
        ],
        message,
    );
}

#[test]
fn min_and_max_refuse_an_unorderable_argument_in_either_call_mode() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT MIN(s) FROM (SELECT STRUCT(1.0 AS a) AS s)",
                "MIN is not defined for arguments of type STRUCT<a DOUBLE>",
            ),
            (
                "SELECT MIN(s) FROM (SELECT STRUCT(1 AS `a b`) AS s)",
                "MIN is not defined for arguments of type STRUCT<`a b` INT64>",
            ),
            (
                "SELECT MIN(x) FROM (SELECT [1.5] AS x)",
                "MIN is not defined for arguments of type ARRAY<DOUBLE>",
            ),
            (
                "SELECT MAX(x) FROM (SELECT [1] AS x)",
                "MAX is not defined for arguments of type ARRAY<INT64>",
            ),
            (
                "SELECT MIN([])",
                "MIN is not defined for arguments of type empty array",
            ),
            (
                "SELECT MAX([]) OVER () FROM t",
                "MAX is not defined for arguments of type empty array",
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
fn array_concat_and_array_is_distinct_require_an_array_before_matching() {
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
        let rejection = |sql| super::rejected_against(&catalog(), sql).bigquery_string();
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
fn percentile_disc_argument_must_support_ordering() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT PERCENTILE_DISC([1], 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
                 does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(STRUCT(1 AS x), 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type STRUCT<x \
                 INT64> does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(j, 1) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type JSON does \
                 not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC([1], 2) OVER () FROM t",
                "ERROR: Argument 1 to PERCENTILE_DISC must support ordering; Type ARRAY<INT64> \
                 does not [at 1:24]",
            ),
            (
                "SELECT PERCENTILE_DISC(i, 2) OVER () FROM t",
                "ERROR: Argument 2 to PERCENTILE_DISC must be between 0 and 1 [at 1:27]",
            ),
        ],
        Error::upstream_string,
    );
    assert_call_shapes(&[
        (
            "SELECT PERCENTILE_DISC(i, 1) OVER () FROM t",
            "percentile_disc(INT64, FLOAT64) -> INT64",
        ),
        (
            "SELECT PERCENTILE_CONT(f, 1) OVER () FROM t",
            "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64",
        ),
    ]);
}

#[test]
fn the_percentile_decimal_rows_constrain_all_or_last_not_any() {
    assert_call_shapes(&[
        (
            "SELECT PERCENTILE_CONT(n, 0.5) OVER () FROM t",
            "percentile_cont(FLOAT64, FLOAT64) -> FLOAT64",
        ),
        (
            "SELECT PERCENTILE_DISC(n, 0.5) OVER () FROM t",
            "percentile_disc(NUMERIC, FLOAT64) -> NUMERIC",
        ),
        (
            "SELECT PERCENTILE_CONT(n, CAST(1 AS NUMERIC)) OVER () FROM t",
            "percentile_cont(NUMERIC, NUMERIC) -> NUMERIC",
        ),
        (
            "SELECT PERCENTILE_DISC(s, CAST(1 AS NUMERIC)) OVER () FROM t",
            "percentile_disc(STRING, NUMERIC) -> STRING",
        ),
    ]);
}

#[test]
fn the_trunc_family_checks_its_date_part_before_coercion() {
    assert_call_shapes(&[
        (
            "SELECT DATE_TRUNC(DATE '2020-03-05', MONTH)",
            "date_trunc(DATE, DATE_TIME_PART) -> DATE",
        ),
        (
            "SELECT LAST_DAY(DATE '2020-01-01')",
            "last_day(DATE) -> DATE",
        ),
        (
            "SELECT LAST_DAY(DATE '2020-01-01', WEEK)",
            "last_day(DATE, DATE_TIME_PART) -> DATE",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT DATE_TRUNC(DATE '2020-01-01', HOUR)",
                "DATE_TRUNC does not support the HOUR date part",
            ),
            (
                "SELECT TIMESTAMP_TRUNC(DATE '2020-01-01', HOUR)",
                "TIMESTAMP_TRUNC does not support the HOUR date part",
            ),
            (
                "SELECT LAST_DAY(DATE '2020-01-01', DAY)",
                "LAST_DAY does not support the DAY date part",
            ),
        ],
        message,
    );
}

#[test]
fn the_diff_family_reads_its_date_part_from_the_third_argument() {
    assert_call_shapes(&[
        (
            "SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', YEAR)",
            "date_diff(DATE, DATE, DATE_TIME_PART) -> INT64",
        ),
        (
            "SELECT TIMESTAMP_TRUNC(ts, YEAR) FROM temporal",
            "timestamp_trunc(TIMESTAMP, DATE_TIME_PART) -> TIMESTAMP",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT DATE_DIFF(DATE '2020-01-01', DATE '2019-12-31', HOUR)",
                "DATE_DIFF does not support the HOUR date part when the argument is DATE type",
            ),
            (
                "SELECT TIMESTAMP_DIFF(ts, ts, YEAR) FROM temporal",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type",
            ),
        ],
        message,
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
    assert_call_shapes(&[
        (
            "SELECT TIMESTAMP_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)",
            "timestamp_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
        ),
        (
            "SELECT DATETIME_DIFF(NULL, TIMESTAMP '2020-01-01 00:00:00+00', YEAR)",
            "datetime_diff(TIMESTAMP, TIMESTAMP, DATE_TIME_PART) -> INT64",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT TIMESTAMP_DIFF(TIMESTAMP '2020-01-01 00:00:00+00', NULL, YEAR)",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type",
            ),
            (
                "SELECT TIMESTAMP_DIFF(ERROR('x'), NULL, YEAR)",
                "TIMESTAMP_DIFF does not support the YEAR date part when the argument is \
                 TIMESTAMP type",
            ),
            (
                "SELECT TIMESTAMP_DIFF(NULL, NULL, NANOSECOND)",
                "TIMESTAMP_DIFF does not support the NANOSECOND date part when the argument is \
                 NULL type",
            ),
        ],
        message,
    );
}

#[test]
fn the_add_sub_family_flattens_its_interval_argument() {
    assert_call_shapes(&[
        (
            "SELECT DATE_ADD(DATE '2020-01-31', INTERVAL 1 MONTH)",
            "date_add(DATE, INT64, DATE_TIME_PART) -> DATE",
        ),
        (
            "SELECT TIMESTAMP_SUB(ts, INTERVAL 1 HOUR) FROM temporal",
            "timestamp_sub(TIMESTAMP, INT64, DATE_TIME_PART) -> TIMESTAMP",
        ),
        (
            "SELECT TIME_ADD(tm, INTERVAL 1 HOUR) FROM temporal",
            "time_add(TIME, INT64, DATE_TIME_PART) -> TIME",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 HOUR)",
                "DATE_ADD does not support the HOUR date part when the argument is DATE type",
            ),
            (
                "SELECT TIMESTAMP_ADD(TIMESTAMP '2020-01-01 00:00:00+00', INTERVAL 1 MONTH)",
                "TIMESTAMP_ADD does not support the MONTH date part when the argument is \
                 TIMESTAMP type",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', 1)",
                "Expected INTERVAL expression",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 YEAR TO MONTH)",
                "INTERVAL argument only support single date part field.",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL DATE '2020-01-01' DAY)",
                "Interval value must be coercible to INT64 type",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, 2)",
                "No matching signature for function DATE_ADD for argument types: DATE, \
                 INTERVAL INT64 DATE_TIME_PART, INT64\n  \
                 Signature: DATE_ADD(DATE, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments\n  \
                 Signature: DATE_ADD(DATETIME, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments\n  \
                 Signature: DATE_ADD(TIMESTAMP, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Signature accepts at most 3 arguments, found 4 arguments",
            ),
            (
                "SELECT DATE_ADD(DATE '2020-01-01', INTERVAL 1 DAY, x => 1)",
                "No matching signature for function DATE_ADD for argument types: DATE, \
                 INTERVAL INT64 DATE_TIME_PART, INT64\n  \
                 Signature: DATE_ADD(DATE, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature\n  \
                 Signature: DATE_ADD(DATETIME, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature\n  \
                 Signature: DATE_ADD(TIMESTAMP, INTERVAL INT64 DATE_TIME_PART)\n    \
                 Named argument `x` does not exist in signature",
            ),
            (
                "SELECT TIME_ADD(tm, INTERVAL 1 DAY) FROM temporal",
                "TIME_ADD does not support the DAY date part",
            ),
        ],
        message,
    );
}

#[test]
fn a_date_part_argument_is_a_name_and_not_an_expression() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT DATE_TRUNC(DATE '2020-01-01', BOGUS)",
                "A valid date part name is required but found BOGUS",
            ),
            (
                "SELECT DATE_TRUNC(d, i) FROM temporal",
                "A valid date part name is required but found i",
            ),
        ],
        message,
    );
}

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
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT PARSE_JSON('{}', 'exact')",
                "No matching signature for function PARSE_JSON\n  \
                 Argument types: STRING, STRING\n  \
                 Signature: PARSE_JSON(STRING, [wide_number_mode => STRING])\n    \
                 Positional argument at 2 is invalid because argument `wide_number_mode` can \
                 only be referred to by name",
            ),
            (
                "SELECT TO_JSON(1, false)",
                "No matching signature for function TO_JSON\n  \
                 Argument types: INT64, BOOL\n  \
                 Signature: TO_JSON(T1, [stringify_wide_numbers => BOOL])\n    \
                 Positional argument at 2 is invalid because argument `stringify_wide_numbers` \
                 can only be referred to by name",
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
                 Positional argument at 3 is invalid because argument `max_distance` can only \
                 be referred to by name\n  \
                 Signature: EDIT_DISTANCE(BYTES, BYTES, [max_distance => INT64])\n    \
                 Positional argument at 3 is invalid because argument `max_distance` can only \
                 be referred to by name",
            ),
        ],
        message,
    );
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
    assert_replies_against(
        &catalog(),
        &[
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
        ],
        message,
    );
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

#[test]
fn googlesql_functions_bigquery_lacks_are_not_found() {
    assert_replies_against(
        &catalog(),
        &[
            ("SELECT NO_SUCH_FUNC(1)", "Function not found: NO_SUCH_FUNC"),
            ("SELECT RADIANS(360)", "Function not found: RADIANS"),
            ("SELECT DEGREES(1.0)", "Function not found: DEGREES"),
            ("SELECT UCASE('a')", "Function not found: UCASE"),
            ("SELECT DOUBLE(JSON '1')", "Function not found: DOUBLE"),
            (
                "SELECT REGEXP_MATCH('abc', 'b')",
                "Function not found: REGEXP_MATCH",
            ),
            (
                "SELECT BIT_CAST_TO_INT64(1)",
                "Function not found: BIT_CAST_TO_INT64",
            ),
            (
                "SELECT BIT_CAST_TO_UINT32(1)",
                "Function not found: BIT_CAST_TO_UINT32",
            ),
            ("SELECT NULLIFERROR(1)", "Function not found: NULLIFERROR"),
            (
                "SELECT ADD_MONTHS(DATE '2020-01-01', 1)",
                "Function not found: ADD_MONTHS",
            ),
            (
                "SELECT NEXT_DAY(DATE '2020-01-01', 'MONDAY')",
                "Function not found: NEXT_DAY",
            ),
            (
                "SELECT MONTHS_BETWEEN(DATE '2020-03-01', DATE '2020-01-01')",
                "Function not found: MONTHS_BETWEEN",
            ),
            (
                "SELECT ZSTD_COMPRESS('a')",
                "Function not found: ZSTD_COMPRESS",
            ),
            (
                "SELECT ZSTD_DECOMPRESS_TO_STRING(b'x')",
                "Function not found: ZSTD_DECOMPRESS_TO_STRING",
            ),
            (
                "SELECT TO_SECONDS_INTERVAL(INTERVAL 1 DAY)",
                "Function not found: TO_SECONDS_INTERVAL",
            ),
            (
                "SELECT SPLIT_SUBSTR('a', 'b', 1)",
                "Function not found: SPLIT_SUBSTR",
            ),
            (
                "SELECT INT64_ARRAY(JSON '[1]')",
                "Function not found: INT64_ARRAY",
            ),
            (
                "SELECT STRING_ARRAY(JSON '[\"a\"]')",
                "Function not found: STRING_ARRAY",
            ),
            (
                "SELECT INT32(JSON '1')",
                "Function not found: INT32; Did you mean int64?",
            ),
            (
                "SELECT IFERROR(1, 2)",
                "Function not found: IFERROR; Did you mean error?",
            ),
        ],
        message,
    );
    let lcase = super::rejected_against(&catalog(), "SELECT LCASE('A')");
    assert!(lcase.message().starts_with("Function not found: LCASE"));
}

#[test]
fn an_unknown_function_suggests_a_similar_builtin() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT SUMM(1)",
                "Function not found: SUMM; Did you mean sum?",
            ),
            (
                "SELECT sUmM(1)",
                "Function not found: sUmM; Did you mean sum?",
            ),
            (
                "SELECT ARRAY_LENGTHX([1])",
                "Function not found: ARRAY_LENGTHX; Did you mean array_length?",
            ),
            (
                "SELECT totally_unknown_fn(1)",
                "Function not found: totally_unknown_fn",
            ),
            (
                "SELECT SUMM(1) @{k=1}",
                "Function not found: SUMM; Did you mean sum?",
            ),
            (
                "SELECT SAFE.SUMM(1)",
                "Function not found: SUMM; Did you mean SAFE.sum?",
            ),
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
        ],
        message,
    );
    let lcase = super::rejected_against(&catalog(), "SELECT LCASE('a') OVER () FROM UNNEST([1])");
    assert!(
        lcase
            .message()
            .starts_with("Function not found: LCASE; Did you mean ")
    );
}

#[test]
fn st_area_and_hll_count_init_resolve_their_result_types() {
    assert_call_shapes(&[
        (
            "SELECT ST_AREA(ST_GEOGPOINT(1, 2))",
            "st_area(GEOGRAPHY) -> FLOAT64",
        ),
        (
            "SELECT HLL_COUNT.INIT(x) FROM UNNEST([1]) x",
            "hll_count.init(INT64) -> BYTES",
        ),
    ]);
}

#[test]
fn array_and_string_aggregate_signatures_are_exact() {
    assert_call_shapes(&[
        (
            "SELECT ARRAY_AGG(x) FROM UNNEST([1, 2]) x",
            "array_agg(INT64) -> ARRAY<INT64>",
        ),
        (
            "SELECT STRING_AGG(x) FROM UNNEST(['a']) x",
            "string_agg(STRING) -> STRING",
        ),
        (
            "SELECT STRING_AGG(x, '|') FROM UNNEST(['a']) x",
            "string_agg(STRING, STRING) -> STRING",
        ),
        (
            "SELECT ARRAY_CONCAT_AGG(x) FROM (SELECT [1] x UNION ALL SELECT [2])",
            "array_concat_agg(ARRAY<INT64>) -> ARRAY<INT64>",
        ),
    ]);
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ARRAY_AGG([x]) FROM UNNEST([1]) x",
                "The argument to ARRAY_AGG must not be an array type but was ARRAY<INT64>",
            ),
            (
                "SELECT STRING_AGG(x, x) FROM UNNEST(['a']) x",
                "Argument 2 to STRING_AGG must be a literal or query parameter",
            ),
        ],
        message,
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
    assert_replies_against(
        &catalog(),
        &[(
            "SELECT APPROX_TOP_SUM(i, s, 1) FROM t",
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
        )],
        message,
    );
}

#[test]
fn the_approx_top_family_keeps_bigquerys_count_argument_gates() {
    // Signature inference refuses an array of arrays ahead of the ordering constraint, and the
    // runtime cap of 100000 quantiles is no analysis check.
    assert_replies_against(
        &catalog(),
        &[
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
                "ERROR: Argument 1 to APPROX_TOP_COUNT must support grouping; Type JSON does \
                 not [at 1:25]",
            ),
            (
                "SELECT APPROX_QUANTILES([i], 2) FROM t",
                "ERROR: No matching signature for aggregate function APPROX_QUANTILES\n  \
                 Argument types: ARRAY<INT64>, INT64\n  \
                 Signature: APPROX_QUANTILES(T1, INT64)\n    \
                 <array<T1>> is inferred to be array of array, which is not supported [at 1:8]",
            ),
            (
                "SELECT APPROX_QUANTILES(i, 100001) FROM t",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::upstream_string,
    );
}

#[test]
fn round_takes_a_rounding_mode_only_as_a_string_literal() {
    assert_call_shapes(&[
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
            "round(NUMERIC, INT64, ROUNDING_MODE) -> NUMERIC",
        ),
        (
            "SELECT ROUND(BIGNUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')",
            "round(BIGNUMERIC, INT64, ROUNDING_MODE) -> BIGNUMERIC",
        ),
    ]);
    // The mode folds to the number the proto declares for its name.
    for (sql, number) in [
        (
            "SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_AWAY_FROM_ZERO')",
            1,
        ),
        ("SELECT ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')", 2),
    ] {
        let dump = analyzed(sql).debug_string();
        let folded = format!("Literal(Enum({number})) [ROUNDING_MODE]");
        assert!(dump.contains(&folded), "{sql}:\n{dump}");
    }
    let listing = |types: &str, numeric: &str, bignumeric: &str| {
        let too_many =
            |count: &str| format!("Signature accepts at most {count}, found 3 arguments");
        format!(
            "No matching signature for function ROUND\n  Argument types: {types}\n  \
             Signature: ROUND(FLOAT64)\n    {one}\n  Signature: ROUND(NUMERIC)\n    {one}\n  \
             Signature: ROUND(BIGNUMERIC)\n    {one}\n  Signature: ROUND(FLOAT64, INT64)\n    \
             {two}\n  Signature: ROUND(NUMERIC, INT64)\n    {two}\n  \
             Signature: ROUND(BIGNUMERIC, INT64)\n    {two}\n  \
             Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)\n    {numeric}\n  \
             Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)\n    {bignumeric}",
            one = too_many("1 argument"),
            two = too_many("2 arguments"),
        )
    };
    let uncoercible = |ty: &str| {
        let reason =
            format!("Argument 3: Unable to coerce type {ty} to expected type ROUNDING_MODE");
        listing(&format!("NUMERIC, INT64, {ty}"), &reason, &reason)
    };
    assert_replies_against(
        &catalog(),
        &[
            ("SELECT ROUND(NUMERIC '1.5', 0, NULL)", ACCEPTED_OUTRIGHT),
            (
                "SELECT ROUND(NUMERIC '1.5', NULL, 'ROUND_HALF_EVEN')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT SAFE.ROUND(NUMERIC '1.5', 0, 'ROUND_HALF_EVEN')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT CAST('ROUND_HALF_EVEN' AS ROUNDING_MODE)",
                "Type not found: ROUNDING_MODE",
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, s) FROM t",
                &uncoercible("STRING"),
            ),
            (
                "SELECT ROUND(NUMERIC '1.5', 0, b'ROUND_HALF_EVEN')",
                &uncoercible("BYTES"),
            ),
            ("SELECT ROUND(NUMERIC '1.5', 0, 1)", &uncoercible("INT64")),
            (
                "SELECT ROUND(1.5, 0, 'ROUND_HALF_EVEN')",
                &listing(
                    "FLOAT64, INT64, STRING",
                    "At least one argument must have NUMERIC type",
                    "At least one argument must have BigNumeric type",
                ),
            ),
        ],
        message,
    );
    // An unknown mode is refused at the argument, suggesting only valid modes.
    assert_service_replies(&[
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
            "Could not cast literal \"ROUND_HALF_AWAY_FROM_ZERD\" to type ROUNDING_MODE; Did \
             you mean 'ROUND_HALF_AWAY_FROM_ZERO'? at [1:32]",
        ),
        (
            "SELECT ROUND(NUMERIC '1.5', 0, '')",
            r#"Could not cast literal "" to type ROUNDING_MODE at [1:32]"#,
        ),
    ]);
}

#[test]
fn max_by_and_min_by_pair_an_unconstrained_value_with_an_orderable_key() {
    assert_call_shapes(&[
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
    ]);
}

#[test]
fn max_by_and_min_by_reject_a_key_of_a_type_that_does_not_order() {
    assert_replies_against(
        &catalog(),
        &[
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
        ],
        Error::upstream_string,
    );
}

#[test]
fn max_by_and_min_by_list_one_two_argument_signature() {
    assert_replies_against(
        &catalog(),
        &[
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
        ],
        Error::upstream_string,
    );
}

#[test]
fn no_registered_builtin_name_is_reported_as_not_found() {
    for builtin in BuiltinFunction::ALL {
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

#[test]
fn geography_functions_return_their_registered_types() {
    for (expression, expected) in [
        (
            "ST_ANGLE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_ASBINARY(CAST(NULL AS GEOGRAPHY))", "BYTES"),
        ("ST_ASGEOJSON(CAST(NULL AS GEOGRAPHY))", "STRING"),
        ("ST_ASTEXT(CAST(NULL AS GEOGRAPHY))", "STRING"),
        ("ST_GEOMETRYTYPE(CAST(NULL AS GEOGRAPHY))", "STRING"),
        (
            "ST_AZIMUTH(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_LINELOCATEPOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_BOUNDARY(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_CENTROID(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_CONVEXHULL(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_ENDPOINT(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_EXTERIORRING(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_STARTPOINT(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        (
            "ST_BOUNDINGBOX(CAST(NULL AS GEOGRAPHY))",
            "STRUCT<xmin FLOAT64, ymin FLOAT64, xmax FLOAT64, ymax FLOAT64>",
        ),
        ("ST_BUFFER(CAST(NULL AS GEOGRAPHY), 1.0)", "GEOGRAPHY"),
        (
            "ST_BUFFERWITHTOLERANCE(CAST(NULL AS GEOGRAPHY), 1.0, 0.5)",
            "GEOGRAPHY",
        ),
        (
            "ST_CLOSESTPOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_CONTAINS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_COVEREDBY(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_COVERS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_DISJOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_EQUALS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_INTERSECTS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_TOUCHES(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_WITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_DIFFERENCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_INTERSECTION(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        ("ST_DIMENSION(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NPOINTS(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NUMGEOMETRIES(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NUMPOINTS(CAST(NULL AS GEOGRAPHY))", "INT64"),
        (
            "ST_DISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_MAXDISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_DUMP(CAST(NULL AS GEOGRAPHY))", "ARRAY<GEOGRAPHY>"),
        (
            "ST_INTERIORRINGS(CAST(NULL AS GEOGRAPHY))",
            "ARRAY<GEOGRAPHY>",
        ),
        (
            "ST_DWITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), 1.0)",
            "BOOL",
        ),
        (
            "ST_HAUSDORFFDWITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), 1.0)",
            "BOOL",
        ),
        ("ST_GEOGFROM(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGFROMGEOJSON(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGFROMWKB(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGPOINTFROMGEOHASH(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOHASH(CAST(NULL AS GEOGRAPHY))", "STRING"),
        (
            "ST_HAUSDORFFDISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_INTERSECTSBOX(CAST(NULL AS GEOGRAPHY), 0.0, 0.0, 1.0, 1.0)",
            "BOOL",
        ),
        ("ST_ISCLOSED(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISCOLLECTION(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISEMPTY(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISRING(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_LENGTH(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_PERIMETER(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_X(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_Y(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        (
            "ST_LINEINTERPOLATEPOINT(CAST(NULL AS GEOGRAPHY), 0.5)",
            "GEOGRAPHY",
        ),
        ("ST_SIMPLIFY(CAST(NULL AS GEOGRAPHY), 0.5)", "GEOGRAPHY"),
        ("ST_SNAPTOGRID(CAST(NULL AS GEOGRAPHY), 0.5)", "GEOGRAPHY"),
        (
            "ST_LINESUBSTRING(CAST(NULL AS GEOGRAPHY), 0.2, 0.8)",
            "GEOGRAPHY",
        ),
        (
            "ST_MAKELINE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_UNION(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        ("ST_MAKEPOLYGON(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_MAKEPOLYGONORIENTED(ARRAY<GEOGRAPHY>[])", "GEOGRAPHY"),
        ("ST_POINTN(CAST(NULL AS GEOGRAPHY), 1)", "GEOGRAPHY"),
        (
            "ST_REGIONSTATS(CAST(NULL AS GEOGRAPHY), 'x')",
            "STRUCT<count INT64, min FLOAT64, max FLOAT64, stdDev FLOAT64, sum FLOAT64, \
             mean FLOAT64, area FLOAT64>",
        ),
        ("S2_CELLIDFROMPOINT(CAST(NULL AS GEOGRAPHY))", "INT64"),
        (
            "S2_COVERINGCELLIDS(CAST(NULL AS GEOGRAPHY))",
            "ARRAY<INT64>",
        ),
    ] {
        assert_eq!(
            output_types(&format!("SELECT {expression}")),
            [expected],
            "{expression}"
        );
    }
}

#[test]
fn st_nearest_neighbors_carries_its_first_argument_type_into_its_result() {
    for (neighbor, expected) in [
        ("1", "ARRAY<STRUCT<neighbor INT64, distance FLOAT64>>"),
        (
            "STRUCT(1 AS x)",
            "ARRAY<STRUCT<neighbor STRUCT<x INT64>, distance FLOAT64>>",
        ),
    ] {
        let sql = format!(
            "SELECT ST_NEAREST_NEIGHBORS({neighbor}, ST_GEOGPOINT(0,0), \
             ST_GEOGPOINT(1,1), 2) OVER () FROM UNNEST([1])"
        );
        assert_eq!(output_types(&sql), [expected], "{sql}");
    }
}

#[test]
fn named_geography_arguments_are_stored_in_signature_order() {
    let statement = analyzed("SELECT ST_GEOGFROMWKB(b'', planar => FALSE, oriented => TRUE)");
    let (args, signature) = builtin_call(&statement, BuiltinFunction::StGeogfromwkb);
    assert_eq!(
        literal_values(&args[1..]),
        [
            r::Value::Bool(true),
            r::Value::Bool(false),
            r::Value::Bool(false)
        ]
    );
    assert_eq!(signature[1].name(), Some("oriented"));
    assert_eq!(signature[2].name(), Some("planar"));
    assert_eq!(signature[3].occurrences, 1);
}

#[test]
fn geography_defaults_are_materialized_only_for_the_selected_signature() {
    use BuiltinFunction as B;
    use r::Value::{Bool, Float64, Int64};
    let round_both = || {
        [
            r::Value::String("ROUND".into()),
            r::Value::String("BOTH".into()),
        ]
    };
    for (sql, builtin, written, defaults) in [
        (
            "SELECT S2_CELLIDFROMPOINT(NULL)",
            B::S2Cellidfrompoint,
            1,
            vec![Int64(30)],
        ),
        (
            "SELECT S2_COVERINGCELLIDS(NULL)",
            B::S2Coveringcellids,
            1,
            vec![Int64(0), Int64(30), Int64(8), Float64(0.0)],
        ),
        (
            "SELECT ST_BUFFER(NULL, 1)",
            B::StBuffer,
            2,
            [Float64(8.0), Bool(false)]
                .into_iter()
                .chain(round_both())
                .collect(),
        ),
        (
            "SELECT ST_BUFFERWITHTOLERANCE(NULL, 1, 0.5)",
            B::StBufferwithtolerance,
            3,
            [Bool(false)].into_iter().chain(round_both()).collect(),
        ),
        ("SELECT ST_GEOGFROMWKB(b'')", B::StGeogfromwkb, 1, vec![]),
        (
            "SELECT ST_GEOGFROMWKB(b'', make_valid => TRUE)",
            B::StGeogfromwkb,
            1,
            vec![Bool(false), Bool(false), Bool(true)],
        ),
        (
            "SELECT ST_GEOGFROMTEXT('POINT(0 0)')",
            B::StGeogfromtext,
            1,
            vec![],
        ),
        (
            "SELECT ST_GEOGFROMTEXT('POINT(0 0)', planar => TRUE)",
            B::StGeogfromtext,
            1,
            vec![Bool(false), Bool(true), Bool(false)],
        ),
        (
            "SELECT ST_GEOGFROMGEOJSON('{}')",
            B::StGeogfromgeojson,
            1,
            vec![],
        ),
        (
            "SELECT ST_HAUSDORFFDISTANCE(NULL, NULL)",
            B::StHausdorffdistance,
            2,
            vec![Bool(false)],
        ),
        (
            "SELECT ST_HAUSDORFFDWITHIN(NULL, NULL, 1)",
            B::StHausdorffdwithin,
            3,
            vec![Bool(false)],
        ),
    ] {
        let statement = analyzed(sql);
        let (args, signature) = builtin_call(&statement, builtin);
        assert_eq!(literal_values(&args[written..]), defaults, "{sql}");
        for slot in &signature[written..] {
            assert_eq!(slot.occurrences, usize::from(!defaults.is_empty()), "{sql}");
        }
    }
}

#[test]
fn key_chains_return_the_structs_the_encryption_functions_consume() {
    assert_eq!(
        output_types("SELECT KEYS.KEYSET_CHAIN('x', b'x'), DLP_KEY_CHAIN('x', b'x')"),
        [
            "STRUCT<kms_resource_name STRING, first_level_keyset BYTES, second_level_keyset BYTES>",
            "STRUCT<kms_resource_name STRING, wrapped_key BYTES>",
        ]
    );
    assert_eq!(
        output_types(
            "SELECT AEAD.DECRYPT_STRING(KEYS.KEYSET_CHAIN('x', b'x'), b'x', ''), \
             DLP_DETERMINISTIC_ENCRYPT(DLP_KEY_CHAIN('x', b'x'), 'x', '')"
        ),
        ["STRING", "STRING"]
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
fn array_first_n_returns_its_input_array_type() {
    assert_eq!(
        output_types(
            "SELECT ARRAY_FIRST_N([STRUCT('x' AS label)], 1), \
             ARRAY_FIRST_N([DATE '2026-09-16'], 1)"
        ),
        ["ARRAY<STRUCT<label STRING>>", "ARRAY<DATE>"]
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
fn mixed_sign_rows_are_listed_and_never_matched() {
    // UINT64 is outside BigQuery's type system, so every signature naming it is dropped before
    // matching, as googlesql-frontend does under PRODUCT_EXTERNAL.
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "SimpleTypes",
        vec![
            Column::new("int64", Type::Int64),
            Column::new("uint64", Type::Uint64),
        ],
    ));
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT int64 = uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator = for argument types: INT64, UINT64\n  \
                 Signature: T1 = T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:8]",
            ),
            (
                "SELECT int64 IS DISTINCT FROM uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator IS DISTINCT FROM\n  \
                 Argument types: INT64, UINT64\n  \
                 Signature: T1 IS DISTINCT FROM T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:8]",
            ),
            (
                "SELECT int64 BETWEEN uint64 AND uint64 FROM SimpleTypes",
                "ERROR: No matching signature for operator BETWEEN\n  \
                 Argument types: INT64, UINT64, UINT64\n  \
                 Signature: (T1) BETWEEN (T1) AND (T1)\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {INT64, UINT64} [at 1:14]",
            ),
        ],
        Error::upstream_string,
    );
    for sql in [
        "SELECT int64 = uint64 FROM SimpleTypes",
        "SELECT int64 IN (uint64) FROM SimpleTypes",
        "SELECT CASE int64 WHEN uint64 THEN 1 ELSE 2 END FROM SimpleTypes",
        "SELECT NULLIF(int64, uint64) FROM SimpleTypes",
        "SELECT IFNULL(int64, uint64) FROM SimpleTypes",
        "SELECT COALESCE(int64, uint64) FROM SimpleTypes",
    ] {
        let error = super::rejected_against(&catalog, sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature),
            "for `{sql}`: {error:?}"
        );
    }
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
