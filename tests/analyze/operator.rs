use super::{assert_outcomes, assert_resolves, catalog, rejected, rejected_with, resolved};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

#[test]
fn both_not_equal_spellings_lower_to_the_same_builtin() {
    assert_eq!(
        resolved("SELECT x <> 0 AS d FROM t"),
        resolved("SELECT x != 0 AS d FROM t"),
    );
}

#[test]
fn operators_lower_to_their_builtins() {
    for (sql, call) in [
        (
            "SELECT TRUE IS NULL",
            "$is_null(Literal(Bool(true)) [BOOL]) [BOOL]",
        ),
        (
            "SELECT NULL IS NULL",
            "$is_null(Literal(Null) [INT64]) [BOOL]",
        ),
        (
            "SELECT (x > 0) IS UNKNOWN FROM t",
            "$is_null($greater(ColumnRef(t.x#1) [INT64], Literal(Int64(0)) [INT64]) [BOOL]) [BOOL]",
        ),
        ("SELECT (x > 0) IS TRUE FROM t", "$is_true"),
        (
            "SELECT NULL IS FALSE",
            "$is_false(Literal(Null) [BOOL]) [BOOL]",
        ),
        ("SELECT x NOT BETWEEN 1 AND 10 FROM t", "$not($between("),
        (
            "SELECT x IS NOT DISTINCT FROM 0 FROM t",
            "$is_not_distinct_from(",
        ),
        (
            "SELECT x IS DISTINCT FROM NULL FROM t",
            "$is_distinct_from(",
        ),
        (
            "SELECT NULL IS NOT DISTINCT FROM NULL",
            "$is_not_distinct_from(",
        ),
        ("SELECT x NOT IN (1, 2) FROM t", "$not($in("),
        ("SELECT label NOT LIKE 'a%' FROM t", "$not($like("),
        ("SELECT 3 & 5 FROM t", "$bitwise_and(Literal(Int64(3))"),
        ("SELECT 3 ^ 5 FROM t", "$bitwise_xor("),
        ("SELECT x >> 1 FROM t", "$bitwise_right_shift("),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn case_lowers_with_an_explicit_else_and_supertyped_branches() {
    for (sql, call) in [
        (
            "SELECT CASE WHEN NULL THEN 1 ELSE 0 END",
            "$case_no_value(Literal(Null) [BOOL]",
        ),
        (
            "SELECT CASE WHEN ERROR('x') THEN 1 ELSE 0 END",
            "$case_no_value(Cast(error(Literal(String(\"x\")) [STRING]) [BOOL]) [BOOL]",
        ),
        (
            "SELECT CASE x WHEN 1 THEN 1 ELSE 2.5 END AS c FROM t",
            "c := $query.c#3 [FLOAT64]",
        ),
        (
            "SELECT CASE WHEN true THEN 1 END AS c",
            "$case_no_value(Literal(Bool(true)) [BOOL], Literal(Int64(1)) [INT64], \
             Literal(Null) [INT64]) [INT64]",
        ),
        (
            "SELECT CASE 1 WHEN 1 THEN 'a' END AS c",
            "$case_with_value(Literal(Int64(1)) [INT64], Literal(Int64(1)) [INT64], \
             Literal(String(\"a\")) [STRING], Literal(Null) [STRING]) [STRING]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn a_logical_chain_is_one_variadic_call() {
    assert!(resolved("SELECT (1=1) AND (2=2) AND (3=3) AS c").contains(
        "$and($equal(Literal(Int64(1)) [INT64], Literal(Int64(1)) [INT64]) [BOOL], \
             $equal(Literal(Int64(2)) [INT64], Literal(Int64(2)) [INT64]) [BOOL], \
             $equal(Literal(Int64(3)) [INT64], Literal(Int64(3)) [INT64]) [BOOL]) [BOOL]"
    ));
    assert!(
        resolved("SELECT true OR false OR true AS c")
            .contains("$or(Literal(Bool(true)) [BOOL], Literal(Bool(false)) [BOOL], Literal(Bool(true)) [BOOL]) [BOOL]")
    );
    let long = format!("SELECT {} AS c", vec!["true"; 500].join(" AND "));
    assert!(resolved(&long).contains("c := $query.c#1 [BOOL]"));
}

#[test]
fn bare_null_operands_take_their_slot_type() {
    for (sql, call) in [
        (
            "SELECT NULL OR NULL AS b",
            "$or(Literal(Null) [BOOL], Literal(Null) [BOOL]) [BOOL]",
        ),
        (
            "SELECT CASE WHEN x > 0 THEN NULL ELSE NULL END AS c FROM t",
            "c := $query.c#3 [INT64]",
        ),
        (
            "SELECT NULL IS TRUE AS b",
            "$is_true(Literal(Null) [BOOL]) [BOOL]",
        ),
        (
            "SELECT label BETWEEN 'a' AND NULL AS b FROM t",
            "$between(ColumnRef(t.label#2) [STRING], Literal(String(\"a\")) [STRING], \
             Literal(Null) [STRING]) [BOOL]",
        ),
        (
            "SELECT NULL BETWEEN NULL AND NULL AS b",
            "$between(Literal(Null) [INT64], Literal(Null) [INT64], Literal(Null) [INT64]) [BOOL]",
        ),
        (
            "SELECT label IN ('a', NULL) AS m FROM t",
            "$in(ColumnRef(t.label#2) [STRING], Literal(String(\"a\")) [STRING], \
             Literal(Null) [STRING]) [BOOL]",
        ),
        (
            "SELECT x FROM t WHERE NULL",
            "predicate: Literal(Null) [BOOL]",
        ),
        (
            "SELECT x << NULL FROM t",
            "$bitwise_left_shift(ColumnRef(t.x#1) [INT64], Literal(Null) [INT64]) [INT64]",
        ),
        (
            "SELECT x >> NULL FROM t",
            "$bitwise_right_shift(ColumnRef(t.x#1) [INT64], Literal(Null) [INT64]) [INT64]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn safe_prefix_becomes_an_error_mode_on_the_call() {
    assert!(
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
            .contains("substr({SAFE_ERROR_MODE} ColumnRef(t.label#2) [STRING]")
    );
    assert_eq!(
        resolved("SELECT saFE.SUBSTR(label, 1) AS n FROM t"),
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
    );
    assert_outcomes(&[
        (
            "SELECT safe.safe.length(label) FROM t",
            "Function not found: safe.length at [1:8]",
        ),
        (
            "SELECT safe.net.parse_ip(label) FROM t",
            "Function not found: net.parse_ip at [1:8]",
        ),
        (
            "SELECT safe(label) FROM t",
            "Function not found: safe at [1:8]",
        ),
    ]);
}

#[test]
fn arithmetic_mismatches_list_every_overload() {
    assert_outcomes(&[
        (
            "SELECT 'a' + true",
            "No matching signature for operator +\n  \
             Argument types: STRING, BOOL\n  \
             Signature: INT64 + INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: FLOAT64 + FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: NUMERIC + NUMERIC\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: BIGNUMERIC + BIGNUMERIC\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: DATE + INT64\n    \
             Argument 2: Unable to coerce type BOOL to expected type INT64\n  \
             Signature: INT64 + DATE\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: TIMESTAMP + INTERVAL\n    \
             Argument 2: Unable to coerce type BOOL to expected type INTERVAL\n  \
             Signature: INTERVAL + TIMESTAMP\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: DATE + INTERVAL\n    \
             Argument 2: Unable to coerce type BOOL to expected type INTERVAL\n  \
             Signature: INTERVAL + DATE\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: DATETIME + INTERVAL\n    \
             Argument 2: Unable to coerce type BOOL to expected type INTERVAL\n  \
             Signature: INTERVAL + DATETIME\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: INTERVAL + INTERVAL\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL at [1:8]",
        ),
        (
            "SELECT 'a' * true",
            "No matching signature for operator *\n  \
             Argument types: STRING, BOOL\n  \
             Signature: INT64 * INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: FLOAT64 * FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: NUMERIC * NUMERIC\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: BIGNUMERIC * BIGNUMERIC\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: INTERVAL * INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: INT64 * INTERVAL\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64 at [1:8]",
        ),
        (
            "SELECT -'a'",
            "No matching signature for operator -\n  \
             Argument types: STRING\n  \
             Signature: -(INT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: -(FLOAT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: -(NUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: -(BIGNUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
             Signature: -(INTERVAL)\n    \
             Argument 1: Unable to coerce type STRING to expected type INTERVAL at [1:8]",
        ),
    ]);
    let divide = rejected("SELECT 'a' / true").message().to_string();
    assert!(
        divide.starts_with(
            "No matching signature for operator /\n  \
             Argument types: STRING, BOOL\n  \
             Signature: FLOAT64 / FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64"
        ),
        "{divide}"
    );
}

#[test]
fn a_cast_string_operand_lists_overloads_instead_of_folding() {
    let plus = rejected("SELECT CAST('2020-01-01' AS STRING) + 1").to_string();
    let minus = rejected("SELECT CAST('2020-01-01' AS STRING) - 1").to_string();
    for (reply, head) in [
        (
            &plus,
            "No matching signature for operator +\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 + INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64",
        ),
        (
            &minus,
            "No matching signature for operator -\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 - INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: NUMERIC - NUMERIC",
        ),
    ] {
        assert!(
            reply.starts_with(head) && reply.ends_with(" at [1:8]"),
            "{reply}"
        );
    }
    assert_outcomes(&[
        ("SELECT CAST(NULL AS STRING) + 1", plus.as_str()),
        (
            "SELECT CAST('2020-01-02' AS STRING) - CAST('2020-01-01' AS STRING)",
            &minus.replace(
                "Argument types: STRING, INT64",
                "Argument types: STRING, STRING",
            ),
        ),
    ]);
}

#[test]
fn logical_and_bitwise_mismatches_list_their_overloads() {
    assert_outcomes(&[
        (
            "SELECT NOT 1",
            "No matching signature for operator NOT\n  \
             Argument types: INT64\n  \
             Signature: NOT (BOOL)\n    \
             Argument 1: Unable to coerce type INT64 to expected type BOOL at [1:8]",
        ),
        (
            "SELECT 1 AND 2",
            "No matching signature for operator AND\n  \
             Argument types: INT64, INT64\n  \
             Signature: BOOL AND ([BOOL, ...])\n    \
             Argument 1: Unable to coerce type INT64 to expected type BOOL at [1:8]",
        ),
        (
            "SELECT ~'a'",
            "No matching signature for operator ~\n  \
             Argument types: STRING\n  \
             Signature: ~(INT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: ~(BYTES)\n    \
             Argument 1: Unable to coerce type STRING to expected type BYTES at [1:8]",
        ),
        (
            "SELECT 1 << 'a'",
            "No matching signature for operator <<\n  \
             Argument types: INT64, STRING\n  \
             Signature: INT64 << INT64\n    \
             Argument 2: Unable to coerce type STRING to expected type INT64\n  \
             Signature: BYTES << INT64\n    \
             Argument 1: Unable to coerce type INT64 to expected type BYTES at [1:10]",
        ),
    ]);
}

#[test]
fn bitwise_constraints_precede_signature_matching() {
    assert_outcomes(&[
        (
            "SELECT 1 & 'a'",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw INT64 and STRING at [1:8]",
        ),
        (
            "SELECT 1.5 & 1",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw DOUBLE and INT64 at [1:8]",
        ),
        (
            "SELECT [1] & 1",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw ARRAY<INT64> and INT64 at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a) & 1",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw STRUCT<a INT64> and INT64 at [1:8]",
        ),
        (
            "SELECT b'a' & NULL",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw BYTES and INT64 at [1:8]",
        ),
        (
            "SELECT NULL & 'a'",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw INT64 and STRING at [1:8]",
        ),
        (
            "SELECT 'a' << 1",
            "The first argument to bitwise operator << must be an integer or BYTES but saw STRING at [1:12]",
        ),
        (
            "SELECT [1] << 1",
            "The first argument to bitwise operator << must be an integer or BYTES \
             but saw ARRAY<INT64> at [1:12]",
        ),
        (
            "SELECT 1.5 << 1",
            "The first argument to bitwise operator << must be an integer or BYTES but saw DOUBLE at [1:12]",
        ),
    ]);
}

#[test]
fn comparison_mismatches_list_sorted_input_types() {
    assert_outcomes(&[
        (
            "SELECT DATE '2020-01-01' < true",
            "No matching signature for operator < for argument types: DATE, BOOL\n  \
             Signature: T1 < T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {BOOL, DATE} at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a) = STRUCT()",
            "No matching signature for operator = for argument types: STRUCT<a INT64>, STRUCT<>\n  \
             Signature: T1 = T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRUCT<>, STRUCT<a INT64>} at [1:8]",
        ),
        (
            "SELECT STRUCT() = STRUCT(1 AS a)",
            "No matching signature for operator = for argument types: STRUCT<>, STRUCT<a INT64>\n  \
             Signature: T1 = T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRUCT<>, STRUCT<a INT64>} at [1:8]",
        ),
        (
            "SELECT 'a' LIKE 1",
            "No matching signature for operator LIKE for argument types: STRING, INT64\n  \
             Signature: STRING LIKE STRING\n    \
             Argument 2: Unable to coerce type INT64 to expected type STRING\n  \
             Signature: BYTES LIKE BYTES\n    \
             Argument 1: Unable to coerce type STRING to expected type BYTES at [1:8]",
        ),
        (
            "SELECT b'abc' LIKE '%abc%'",
            "No matching signature for operator LIKE for argument types: BYTES, STRING. \
             STRING and BYTES are different types that are not directly comparable. \
             To write a BYTES literal, use a b-prefixed literal such as b'bytes value'\n  \
             Signature: STRING LIKE STRING\n    \
             Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
             Signature: BYTES LIKE BYTES\n    \
             Argument 2: Unable to coerce type STRING to expected type BYTES at [1:8]",
        ),
        (
            "SELECT b'abc' LIKE CAST('%abc%' AS STRING)",
            "No matching signature for operator LIKE for argument types: BYTES, STRING\n  \
             Signature: STRING LIKE STRING\n    \
             Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
             Signature: BYTES LIKE BYTES\n    \
             Argument 2: Unable to coerce type STRING to expected type BYTES at [1:8]",
        ),
    ]);
    assert_outcomes(&[(
        "SELECT 1 BETWEEN 'a' AND true",
        "No matching signature for operator BETWEEN\n  \
         Argument types: INT64, STRING, BOOL\n  \
         Signature: (T1) BETWEEN (T1) AND (T1)\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, BOOL, STRING} at [1:10]",
    )]);
}

#[test]
fn case_mismatches_list_every_argument_type() {
    assert_outcomes(&[(
        "SELECT CASE WHEN 1 THEN 2 END",
        "No matching signature for operator CASE; all WHEN argument types must be BOOL \
         but found: INT64; actual argument types (WHEN THEN) ELSE: (INT64 INT64) NULL at [1:8]",
    )]);
    assert_outcomes(&[
        (
            "SELECT CASE WHEN true THEN 1 ELSE 'a' END",
            "No matching signature for operator CASE; all THEN/ELSE arguments must be coercible \
             to a common type but found: INT64, STRING; actual argument types (WHEN THEN) ELSE: \
             (BOOL INT64) STRING at [1:8]",
        ),
        (
            "SELECT CASE 1 WHEN 'a' THEN 2 END",
            "No matching signature for operator CASE\n  Argument types: INT64, STRING, INT64, NULL at [1:8]",
        ),
        (
            "SELECT CASE x WHEN 1 THEN 1 ELSE 'z' END FROM t",
            "No matching signature for operator CASE\n  Argument types: INT64, INT64, INT64, STRING at [1:8]",
        ),
    ]);
}

#[test]
fn in_and_like_any_name_the_value_against_the_list_types() {
    assert_outcomes(&[
        (
            "SELECT 1 IN ('a')",
            "No matching signature for operator IN for argument types literal INT64 and \
             {STRING} at [1:10]",
        ),
        (
            "SELECT 'a' LIKE ANY ([], 1)",
            "No matching signature for operator LIKE ANY|SOME for argument types literal \
             STRING and {INT64, []} at [1:12]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT 1 IN ('a', 2, 'a')",
            "No matching signature for operator IN for argument types literal INT64 and \
             {INT64, STRING} at [1:10]",
        ),
        (
            "SELECT x IN (1, label) FROM t",
            "No matching signature for operator IN for argument types INT64 and {INT64, STRING} at [1:10]",
        ),
        (
            "SELECT [] IN ([1], 'a')",
            "No matching signature for operator IN for argument types empty array and \
             {STRING, ARRAY<INT64>} at [1:11]",
        ),
        (
            "SELECT 1.5 LIKE ANY UNNEST(['a'])",
            "No matching signature for operator LIKE ANY|SOME UNNEST for argument types: FLOAT64, \
             ARRAY<STRING> at [1:12]",
        ),
    ]);
}

#[test]
fn operators_accept_matching_operands() {
    assert_resolves(&[
        "SELECT 1 / 2",
        "SELECT 1 + 1",
        "SELECT 1 + 1.5",
        "SELECT -1",
        "SELECT -(1)",
        "SELECT ~1",
        "SELECT ~b'a'",
        "SELECT 1 << 2",
        "SELECT b'a' << 2",
        "SELECT 1 & 2",
        "SELECT b'a' & b'b'",
        "SELECT NOT true",
        "SELECT true AND false",
        "SELECT 1 = 1",
        "SELECT 1 < 1.5",
        "SELECT 'a' LIKE 'b'",
        "SELECT b'a' LIKE b'b'",
        "SELECT 1 BETWEEN 0 AND 2",
        "SELECT 1 IN (1, 2)",
        "SELECT CASE WHEN true THEN 1 ELSE 2 END",
        "SELECT CASE 1 WHEN 1 THEN 'a' END",
        "SELECT 'a' LIKE ANY UNNEST([])",
        "SELECT b'a' LIKE ALL UNNEST([])",
    ]);
}

#[test]
fn an_untyped_empty_array_argument_fails_its_conversion() {
    assert_outcomes(&[(
        "SELECT ABS([])",
        "Could not cast literal [] to type INT64 at [1:12]",
    )]);
}

#[test]
fn timestamp_from_unix_functions_are_not_implemented() {
    for name in [
        "TIMESTAMP_FROM_UNIX_SECONDS",
        "TIMESTAMP_FROM_UNIX_MILLIS",
        "TIMESTAMP_FROM_UNIX_MICROS",
    ] {
        let refusal = format!("Function {name} is not yet implemented");
        let calls = [
            format!("SELECT {name}(1)"),
            format!("SELECT {name}()"),
            format!("SELECT {name}(1, 2)"),
            format!("SELECT {name}('x')"),
            format!("SELECT {name}(nosuchcolumn)"),
            format!("SELECT {name}(nosuchfunction(1))"),
            format!("SELECT SAFE.{name}(1)"),
            format!("SELECT {name}(DISTINCT 1)"),
            format!("SELECT {name}(1) OVER () FROM UNNEST([1]) AS x"),
            format!("SELECT {name}(1), 1 + 'a'"),
            format!("CREATE VIEW v2 AS SELECT {name}(1) AS a"),
        ];
        let cases: Vec<_> = calls.iter().map(|sql| (sql, refusal.as_str())).collect();
        assert_outcomes(&cases);
        assert_outcomes(&[
            (
                format!("SELECT 1 + 'a', {name}(1)"),
                "Could not cast literal \"a\" to type DATE at [1:12]",
            ),
            (
                format!("SELECT nosuchcolumn, {name}(1)"),
                "Unrecognized name: nosuchcolumn at [1:8]",
            ),
        ]);
    }
    assert_resolves(&[
        "SELECT TIMESTAMP_SECONDS(1)",
        "SELECT TIMESTAMP_MILLIS(1)",
        "SELECT TIMESTAMP_MICROS(1)",
    ]);
}

#[test]
fn subscript_rejections_name_the_access_and_the_type() {
    assert_outcomes(&[
        (
            "SELECT 'abc'[offset(0)]",
            "Subscript access using [offset()] is not supported on values of type STRING at [1:13]",
        ),
        (
            "SELECT 'abc'[OFFSET(0,1)]",
            "Subscript access using [OFFSET()] on value of type STRING only support one \
             argument at [1:14]",
        ),
        (
            "SELECT 'abc'[OFFSET(nosuch)]",
            "Unrecognized name: nosuch at [1:21]",
        ),
        (
            "SELECT STRUCT(1 AS a)[OFFSET(0,1)]",
            "Subscript access using [OFFSET()] on structs only supports one argument at [1:23]",
        ),
        (
            "SELECT STRUCT(1 AS a)[offset()]",
            "Subscript access using [offset()] on structs only supports one argument at [1:23]",
        ),
        (
            "SELECT STRUCT(1 AS a)[KEY(nosuch)]",
            "Unrecognized name: nosuch at [1:27]",
        ),
        (
            "SELECT STRUCT(1 AS a)[KEY(0)]",
            "Field access must be OFFSET, SAFE_OFFSET, ORDINAL or SAFE_ORDINAL. at [1:23]",
        ),
        (
            "SELECT STRUCT(1.0 AS a)[OFFSET(5)]",
            "Field offset 5 is out of bounds in STRUCT<a DOUBLE> at [1:25]",
        ),
        (
            "SELECT STRUCT(1 AS `a b`)[OFFSET(5)]",
            "Field offset 5 is out of bounds in STRUCT<`a b` INT64> at [1:27]",
        ),
        (
            "SELECT STRUCT(1 AS a)[ORDINAL(-9223372036854775808)]",
            "Field ordinal -9223372036854775808 is out of bounds in STRUCT<a INT64> at [1:23]",
        ),
    ]);
}

#[test]
fn subscript_wrappers_are_not_functions() {
    for (name, kind, argument) in [
        ("OFFSET", "array", "position"),
        ("ORDINAL", "array", "position"),
        ("SAFE_OFFSET", "array", "position"),
        ("SAFE_ORDINAL", "array", "position"),
        ("KEY", "map", "key"),
        ("SAFE_KEY", "map", "key"),
    ] {
        assert_outcomes(&[(
            format!("SELECT {name}(0)"),
            format!(
                "{name} is not a function. It can only be used for {kind} element access \
                 using {kind}[{name}({argument})] at [1:8]"
            )
            .as_str(),
        )]);
    }
    // The `SAFE.` prefix must not reach the wrapper guard.
    assert_outcomes(&[(
        "SELECT SAFE.OFFSET(0)",
        "Function not found: OFFSET at [1:8]",
    )]);
}

#[test]
fn concat_operator_lowers_by_operand_type() {
    for (sql, call) in [
        (
            r#"SELECT b"a" || b"b" AS v"#,
            "concat(Literal(Bytes([97])) [BYTES], Literal(Bytes([98])) [BYTES]) [BYTES]",
        ),
        ("SELECT arr || arr FROM nested", "array_concat("),
        ("SELECT [] || [1]", "[ARRAY<INT64>]"),
        ("SELECT [1] || []", "[ARRAY<INT64>]"),
        ("SELECT [] || []", "[ARRAY<INT64>]"),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
    assert_resolves(&[
        "SELECT 'a' || 'b'",
        "SELECT 1 || 'a'",
        "SELECT true || 'x'",
        "SELECT [1] || [2] || [3]",
        "SELECT [NULL] || [1]",
        "SELECT CAST(NULL AS STRING) || 'a'",
    ]);
}

#[test]
fn concat_operator_lists_its_four_overloads() {
    let listing = |types: &str| {
        format!(
            "No matching signature for operator ||\n  \
             Argument types: {types}\n  \
             Signature: STRING || ([STRING, ...])\n    \
             Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
             Signature: BYTES || ([BYTES, ...])\n    \
             Argument 2: Unable to coerce type STRING to expected type BYTES\n  \
             Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
             Argument 1: expected array type but found BYTES\n  \
             Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    \
             Argument 1: expected GRAPH_PATH, found BYTES at [1:8]"
        )
    };
    assert_outcomes(&[
        ("SELECT b'a' || 'b'", listing("BYTES, STRING").as_str()),
        (
            "SELECT b'a' || 'b' || 'c'",
            listing("BYTES, STRING, STRING").as_str(),
        ),
    ]);
    assert_outcomes(&[
        (
            r#"SELECT label || b"y" FROM t"#,
            "No matching signature for operator ||\n  Argument types: STRING, BYTES\n  Signature: \
             STRING || ([STRING, ...])\n    Argument 2: Unable to coerce type BYTES to expected \
             type STRING\n  Signature: BYTES || ([BYTES, ...])\n    Argument 1: Unable to coerce \
             type STRING to expected type BYTES\n  Signature: (ARRAY<T1>) || ([ARRAY<T1>, \
             ...])\n    Argument 1: expected array type but found STRING\n  Signature: GRAPH_PATH \
             || ([GRAPH_PATH, ...])\n    Argument 1: expected GRAPH_PATH, found STRING at [1:8]",
        ),
        (
            r#"SELECT x || b"y" FROM t"#,
            "No matching signature for operator ||\n  Argument types: INT64, BYTES\n  Signature: \
             STRING || ([STRING, ...])\n    Argument 2: Unable to coerce type BYTES to expected \
             type STRING\n  Signature: BYTES || ([BYTES, ...])\n    Argument 1: Unable to coerce \
             type INT64 to expected type BYTES\n  Signature: (ARRAY<T1>) || ([ARRAY<T1>, \
             ...])\n    Argument 1: expected array type but found INT64\n  Signature: GRAPH_PATH \
             || ([GRAPH_PATH, ...])\n    Argument 1: expected GRAPH_PATH, found INT64 at [1:8]",
        ),
        (
            "SELECT [1] || 'a'",
            "No matching signature for operator ||\n  Argument types: ARRAY<INT64>, STRING\n  \
             Signature: STRING || ([STRING, ...])\n    Argument 1: Unable to coerce type \
             ARRAY<INT64> to expected type STRING\n  Signature: BYTES || ([BYTES, ...])\n    \
             Argument 1: Unable to coerce type ARRAY<INT64> to expected type BYTES\n  Signature: \
             (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    Argument 2: expected array type but found \
             STRING\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    Argument 1: expected \
             GRAPH_PATH, found ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] || 1",
            "No matching signature for operator ||\n  Argument types: ARRAY<INT64>, INT64\n  \
             Signature: STRING || ([STRING, ...])\n    Argument 1: Unable to coerce type \
             ARRAY<INT64> to expected type STRING\n  Signature: BYTES || ([BYTES, ...])\n    \
             Argument 1: Unable to coerce type ARRAY<INT64> to expected type BYTES\n  Signature: \
             (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    Argument 2: expected array type but found \
             INT64\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    Argument 1: expected \
             GRAPH_PATH, found ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT arr || 'a' FROM nested",
            "No matching signature for operator ||\n  Argument types: ARRAY<INT64>, STRING\n  \
             Signature: STRING || ([STRING, ...])\n    Argument 1: Unable to coerce type \
             ARRAY<INT64> to expected type STRING\n  Signature: BYTES || ([BYTES, ...])\n    \
             Argument 1: Unable to coerce type ARRAY<INT64> to expected type BYTES\n  Signature: \
             (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    Argument 2: expected array type but found \
             STRING\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    Argument 1: expected \
             GRAPH_PATH, found ARRAY<INT64> at [1:8]",
        ),
    ]);
}

#[test]
fn concat_rejections_name_the_failing_slot() {
    let supertype = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                     Unable to find common supertype for templated argument <T1>\n      \
                     Input types for <T1>: {INT64, STRING}";
    let inferred = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                    Unable to coerce type ARRAY<INT64> to inferred array type \
                    ARRAY<FLOAT64> for argument <array<T1>>";
    for (sql, array_mismatch, first) in [
        ("SELECT [1] || ['a']", supertype, "ARRAY<INT64>"),
        ("SELECT ['a'] || [1]", supertype, "ARRAY<STRING>"),
        ("SELECT [1] || [1.5]", inferred, "ARRAY<INT64>"),
        ("SELECT [1.5] || [1]", inferred, "ARRAY<FLOAT64>"),
        (
            "SELECT [x] || [y] FROM (SELECT 1 AS x, 2.5 AS y)",
            inferred,
            "ARRAY<INT64>",
        ),
        (
            "SELECT [x] || [y] FROM (SELECT 'a' AS x, b'b' AS y)",
            "Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRING, BYTES}",
            "ARRAY<STRING>",
        ),
        (
            "SELECT [1] || [2] || 'a'",
            "Argument 3: expected array type but found STRING",
            "ARRAY<INT64>",
        ),
        (
            "SELECT STRUCT(1 AS a) || 'b'",
            "Argument 1: expected array type but found STRUCT<a INT64>",
            "STRUCT<a INT64>",
        ),
        (
            "SELECT JSON '1' || 'b'",
            "Argument 1: expected array type but found JSON",
            "JSON",
        ),
    ] {
        let tail = format!(
            "{array_mismatch}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    \
             Argument 1: expected GRAPH_PATH, found {first}"
        );
        let got = rejected(sql).message().to_string();
        assert!(got.ends_with(&tail), "for `{sql}`: {got}");
    }
    for (sql, part) in [
        (
            "SELECT 'a' || 'b' || b'c'",
            "Argument 3: Unable to coerce type BYTES to expected type STRING",
        ),
        (
            "SELECT NULL || b'a' || 'c'",
            "No matching signature for operator ||\n  Argument types: NULL, BYTES, STRING",
        ),
        (
            "SELECT ['a'] || [] || [1]",
            "Argument types: ARRAY<STRING>, [], ARRAY<INT64>",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.contains(part), "for `{sql}`: {got}");
    }
}

#[test]
fn diagnostic_type_sets_keep_literals_and_parameters_apart() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for (sql, tail) in [
        (
            "SELECT COALESCE(@p, x, 1) FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:8]",
        ),
        (
            "SELECT 1 BETWEEN @p AND x FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:10]",
        ),
        (
            "SELECT [@p] || [x] || [1] FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, \
             ...])\n    Argument 1: expected GRAPH_PATH, found ARRAY<STRING> [at 1:8]",
        ),
    ] {
        let got = rejected_with(&catalog(), sql, &options).upstream_string();
        assert!(got.ends_with(tail), "for `{sql}`: {got}");
    }
    for (sql, tail) in [
        (
            "SELECT COALESCE(x, y, 1) FROM (SELECT 'a' AS x, 'b' AS y)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(ARRAY<INT64>[], [1], 'a')",
            "Input types for <T1>: {STRING, ARRAY<INT64>, ARRAY<INT64>}",
        ),
        (
            "SELECT COALESCE(CAST(NULL AS STRING), x, 1) FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(CAST(NULL AS STRING), 'a', 1)",
            "Input types for <T1>: {INT64, STRING, STRING}",
        ),
        (
            "SELECT COALESCE(CAST('a' AS STRING), x, 1) FROM (SELECT 'b' AS x)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(DATE '2020-01-01', d, 1) FROM (SELECT CURRENT_DATE() AS d)",
            "Input types for <T1>: {INT64, DATE}",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.ends_with(tail), "for `{sql}`: {got}");
    }
    assert_outcomes(&[(
        "SELECT COALESCE(1, TRUE, 'x', b'x', DATE '2020-01-01', TIME '12:00:00', 1, TRUE)",
        "No matching signature for function COALESCE\n  \
         Argument types: INT64, BOOL, STRING, BYTES, DATE, TIME, INT64, BOOL\n  \
         Signature: COALESCE([T1, ...])\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, BOOL, STRING, BYTES, DATE, TIME} at [1:8]",
    )]);
}

#[test]
fn literal_null_operands_are_refused_after_the_call_resolves() {
    assert_outcomes(&[
        (
            "SELECT 1 + NULL",
            "Operands of + cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT NULL + 1",
            "Operands of + cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT NULL + NULL",
            "Operands of + cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT NUMERIC '1' + NULL",
            "Operands of + cannot be literal NULL at [1:22]",
        ),
        (
            "SELECT NULL - 1",
            "Operands of - cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT 2 * NULL",
            "Operands of * cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT 1 / NULL",
            "Operands of / cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT 1 & NULL",
            "Operands of & cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT x | NULL FROM t",
            "Operands of | cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT x ^ NULL FROM t",
            "Operands of ^ cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT 'a' = NULL",
            "Operands of = cannot be literal NULL at [1:14]",
        ),
        (
            "SELECT NULL = 6",
            "Operands of = cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a) = NULL",
            "Operands of = cannot be literal NULL at [1:25]",
        ),
        (
            "SELECT x < NULL FROM t",
            "Operands of < cannot be literal NULL at [1:12]",
        ),
        (
            "SELECT 1 <> NULL",
            "Operands of <> cannot be literal NULL at [1:13]",
        ),
        (
            "SELECT b'a' >= NULL",
            "Operands of >= cannot be literal NULL at [1:16]",
        ),
        (
            "SELECT 'a' LIKE NULL",
            "Operands of LIKE cannot be literal NULL at [1:17]",
        ),
        (
            "SELECT 'a' NOT LIKE NULL",
            "Operands of NOT LIKE cannot be literal NULL at [1:21]",
        ),
        (
            "SELECT 'a' || NULL",
            "Operands of || cannot be literal NULL at [1:15]",
        ),
        (
            "SELECT b'a' || NULL",
            "Operands of || cannot be literal NULL at [1:16]",
        ),
        (
            "SELECT +NULL",
            "Operands of + cannot be literal NULL at [1:9]",
        ),
        (
            "SELECT -NULL",
            "Operands of - cannot be literal NULL at [1:9]",
        ),
        (
            "SELECT ~NULL",
            "Operands of ~ cannot be literal NULL at [1:9]",
        ),
        (
            "SELECT NOT NULL",
            "Operands of NOT cannot be literal NULL at [1:12]",
        ),
        // A parenthesized operand reports the literal inside it.
        (
            "SELECT 1 + (NULL)",
            "Operands of + cannot be literal NULL at [1:13]",
        ),
        (
            "SELECT ((NULL))+1",
            "Operands of + cannot be literal NULL at [1:10]",
        ),
        (
            "SELECT (1) + ((NULL))",
            "Operands of + cannot be literal NULL at [1:16]",
        ),
        (
            "SELECT -(NULL)",
            "Operands of - cannot be literal NULL at [1:10]",
        ),
        (
            "SELECT +(NULL)",
            "Operands of + cannot be literal NULL at [1:10]",
        ),
        (
            "SELECT 'a' || (NULL)",
            "Operands of || cannot be literal NULL at [1:16]",
        ),
    ]);
    // An operand no overload accepts fails the call before the literal NULL is examined.
    for (sql, head) in [
        (
            "SELECT b'a' + NULL",
            "No matching signature for operator +\n  Argument types: BYTES, NULL",
        ),
        (
            "SELECT NULL + b'a'",
            "No matching signature for operator +\n  Argument types: NULL, BYTES",
        ),
        (
            "SELECT TRUE + NULL",
            "No matching signature for operator +\n  Argument types: BOOL, NULL",
        ),
        (
            "SELECT [1] + NULL",
            "No matching signature for operator +\n  Argument types: ARRAY<INT64>, NULL",
        ),
        (
            "SELECT STRUCT(1 AS a) + NULL",
            "No matching signature for operator +\n  Argument types: STRUCT<a INT64>, NULL",
        ),
        (
            "SELECT CAST(NULL AS INT64) + b'a'",
            "No matching signature for operator +\n  Argument types: INT64, BYTES",
        ),
        (
            "SELECT 1 NOT LIKE NULL",
            "No matching signature for operator LIKE for argument types: INT64, NULL",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.starts_with(head), "for `{sql}`: {got}");
    }
    assert_outcomes(&[(
        "SELECT 1 LIKE NULL",
        "No matching signature for operator LIKE for argument types: INT64, NULL\n  \
         Signature: STRING LIKE STRING\n    \
         Argument 1: Unable to coerce type INT64 to expected type STRING\n  \
         Signature: BYTES LIKE BYTES\n    \
         Argument 1: Unable to coerce type INT64 to expected type BYTES at [1:8]",
    )]);
    // None of these may stop at an unported-feature guard.
    assert_outcomes(&[
        (
            "SELECT CURRENT_DATE() + NULL",
            "Operands of + cannot be literal NULL at [1:25]",
        ),
        (
            "SELECT NULL + CURRENT_DATE()",
            "Operands of + cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT CURRENT_DATE() - NULL",
            "Operands of - cannot be literal NULL at [1:25]",
        ),
        (
            "SELECT CURRENT_TIMESTAMP() + NULL",
            "Operands of + cannot be literal NULL at [1:30]",
        ),
        (
            "SELECT CURRENT_DATE() * NULL",
            "No matching signature for operator *\n  Argument types: DATE, NULL\n  Signature: \
             INT64 * INT64\n    Argument 1: Unable to coerce type DATE to expected type INT64\n  \
             Signature: FLOAT64 * FLOAT64\n    Argument 1: Unable to coerce type DATE to expected \
             type FLOAT64\n  Signature: NUMERIC * NUMERIC\n    Argument 1: Unable to coerce type \
             DATE to expected type NUMERIC\n  Signature: BIGNUMERIC * BIGNUMERIC\n    Argument 1: \
             Unable to coerce type DATE to expected type BIGNUMERIC\n  Signature: INTERVAL * \
             INT64\n    Argument 1: Unable to coerce type DATE to expected type INTERVAL\n  \
             Signature: INT64 * INTERVAL\n    Argument 1: Unable to coerce type DATE to expected \
             type INT64 at [1:8]",
        ),
        (
            "SELECT CURRENT_DATE() + CURRENT_DATE()",
            "No matching signature for operator +\n  Argument types: DATE, DATE\n  Signature: \
             INT64 + INT64\n    Argument 1: Unable to coerce type DATE to expected type INT64\n  \
             Signature: FLOAT64 + FLOAT64\n    Argument 1: Unable to coerce type DATE to expected \
             type FLOAT64\n  Signature: NUMERIC + NUMERIC\n    Argument 1: Unable to coerce type \
             DATE to expected type NUMERIC\n  Signature: BIGNUMERIC + BIGNUMERIC\n    Argument 1: \
             Unable to coerce type DATE to expected type BIGNUMERIC\n  Signature: DATE + \
             INT64\n    Argument 2: Unable to coerce type DATE to expected type INT64\n  \
             Signature: INT64 + DATE\n    Argument 1: Unable to coerce type DATE to expected type \
             INT64\n  Signature: TIMESTAMP + INTERVAL\n    Argument 1: Unable to coerce type DATE \
             to expected type TIMESTAMP\n  Signature: INTERVAL + TIMESTAMP\n    Argument 1: \
             Unable to coerce type DATE to expected type INTERVAL\n  Signature: DATE + \
             INTERVAL\n    Argument 2: Unable to coerce type DATE to expected type INTERVAL\n  \
             Signature: INTERVAL + DATE\n    Argument 1: Unable to coerce type DATE to expected \
             type INTERVAL\n  Signature: DATETIME + INTERVAL\n    Argument 2: Unable to coerce \
             type DATE to expected type INTERVAL\n  Signature: INTERVAL + DATETIME\n    Argument \
             1: Unable to coerce type DATE to expected type INTERVAL\n  Signature: INTERVAL + \
             INTERVAL\n    Argument 1: Unable to coerce type DATE to expected type INTERVAL at \
             [1:8]",
        ),
        (
            "SELECT CURRENT_TIMESTAMP() - CURRENT_DATE()",
            "No matching signature for operator -\n  Argument types: TIMESTAMP, DATE\n  Signature: \
             INT64 - INT64\n    Argument 1: Unable to coerce type TIMESTAMP to expected type \
             INT64\n  Signature: NUMERIC - NUMERIC\n    Argument 1: Unable to coerce type \
             TIMESTAMP to expected type NUMERIC\n  Signature: BIGNUMERIC - BIGNUMERIC\n    \
             Argument 1: Unable to coerce type TIMESTAMP to expected type BIGNUMERIC\n  \
             Signature: FLOAT64 - FLOAT64\n    Argument 1: Unable to coerce type TIMESTAMP to \
             expected type FLOAT64\n  Signature: DATE - INT64\n    Argument 1: Unable to coerce \
             type TIMESTAMP to expected type DATE\n  Signature: DATE - DATE\n    Argument 1: \
             Unable to coerce type TIMESTAMP to expected type DATE\n  Signature: TIMESTAMP - \
             TIMESTAMP\n    Argument 2: Unable to coerce type DATE to expected type TIMESTAMP\n  \
             Signature: DATETIME - DATETIME\n    Argument 1: Unable to coerce type TIMESTAMP to \
             expected type DATETIME\n  Signature: TIME - TIME\n    Argument 1: Unable to coerce \
             type TIMESTAMP to expected type TIME\n  Signature: TIMESTAMP - INTERVAL\n    \
             Argument 2: Unable to coerce type DATE to expected type INTERVAL\n  Signature: DATE \
             - INTERVAL\n    Argument 1: Unable to coerce type TIMESTAMP to expected type DATE\n  \
             Signature: DATETIME - INTERVAL\n    Argument 1: Unable to coerce type TIMESTAMP to \
             expected type DATETIME\n  Signature: INTERVAL - INTERVAL\n    Argument 1: Unable to \
             coerce type TIMESTAMP to expected type INTERVAL at [1:8]",
        ),
        (
            "SELECT '2020-01-01' + NULL",
            "Operands of + cannot be literal NULL at [1:23]",
        ),
        (
            "SELECT NULL + '2020-01-01'",
            "Operands of + cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT '2020-01-01' - NULL",
            "Operands of - cannot be literal NULL at [1:23]",
        ),
        (
            "SELECT NULL - '2020-01-01'",
            "Operands of - cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT NULL = STRUCT(1 AS a)",
            "Operands of = cannot be literal NULL at [1:8]",
        ),
        (
            "SELECT STRUCT(STRUCT(1 AS b) AS a) = NULL",
            "Operands of = cannot be literal NULL at [1:38]",
        ),
        (
            "SELECT [1] = NULL",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT NULL = [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT STRUCT([1] AS a) = NULL",
            "Equality is not defined for arguments of type STRUCT<a ARRAY<INT64>> at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a) < NULL",
            "Less than is not defined for arguments of type STRUCT<a INT64> at [1:8]",
        ),
    ]);
    assert_resolves(&["SELECT STRUCT(1 AS a) = STRUCT(2 AS a)"]);
}

#[test]
fn unary_plus_requires_a_numeric_operand() {
    assert!(resolved("SELECT +1.5 AS n").contains("n := $query.n#1 [FLOAT64]"));
    assert_outcomes(&[
        (
            "SELECT +[1]",
            "Operands of + must be numeric type but was ARRAY<INT64> at [1:9]",
        ),
        (
            "SELECT +(('abc'))",
            "Operands of + must be numeric type but was STRING at [1:11]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT +STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)",
            "Operands of + must be numeric type but was \
             STRUCT<a INT64, b INT64, c INT64, ...> at [1:9]",
        ),
        (
            "SELECT +STRUCT(1 AS `sel ect`)",
            "Operands of + must be numeric type but was STRUCT<`sel ect` INT64> at [1:9]",
        ),
        (
            "SELECT +'abc'",
            "Operands of + must be numeric type but was STRING at [1:9]",
        ),
        (
            "SELECT +true",
            "Operands of + must be numeric type but was BOOL at [1:9]",
        ),
        (
            "SELECT +label FROM t",
            "Operands of + must be numeric type but was STRING at [1:9]",
        ),
    ]);
}

#[test]
fn is_true_and_is_false_list_their_bool_signature() {
    let listing = |op: &str, ty: &str| {
        format!(
            "No matching signature for operator {op}\n  \
             Argument types: {ty}\n  \
             Signature: (BOOL) {op}\n    \
             Argument 1: Unable to coerce type {ty} to expected type BOOL"
        )
    };
    let mut cases = Vec::new();
    for (sql, ty) in [
        ("SELECT 1.5 IS TRUE", "FLOAT64"),
        ("SELECT [1] IS TRUE", "ARRAY<INT64>"),
        ("SELECT STRUCT(1 AS a) IS TRUE", "STRUCT<a INT64>"),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) IS TRUE",
            "STRUCT<a INT64, b INT64, c INT64, ...>",
        ),
        (
            "SELECT STRUCT(1 AS `sel ect`) IS TRUE",
            "STRUCT<`sel ect` INT64>",
        ),
        ("SELECT CAST(NULL AS INT64) IS TRUE", "INT64"),
        ("SELECT 1 IS NOT TRUE", "INT64"),
    ] {
        cases.push((sql, format!("{} at [1:8]", listing("IS TRUE", ty))));
    }
    let is_false = format!("{} at [1:8]", listing("IS FALSE", "INT64"));
    cases.push(("SELECT 1 IS FALSE", is_false.clone()));
    cases.push(("SELECT 1 IS NOT FALSE", is_false));
    assert_outcomes(&cases);

    let int_is_true = listing("IS TRUE", "INT64");
    assert_outcomes(&[
        (
            "SELECT 1 IS TRUE",
            format!("{int_is_true} at [1:8]").as_str(),
        ),
        (
            "SELECT     1     IS TRUE",
            format!("{int_is_true} at [1:12]").as_str(),
        ),
        (
            "SELECT (1) IS TRUE",
            format!("{int_is_true} at [1:8]").as_str(),
        ),
    ]);
    assert_resolves(&[
        "SELECT 1 IS NULL",
        "SELECT [1] IS NULL",
        "SELECT STRUCT(1 AS a) IS NULL",
        "SELECT [STRUCT(1 AS a)] IS NOT NULL",
        "SELECT NULL IS NULL",
        "SELECT NULL IS NOT NULL",
        "SELECT TRUE IS TRUE",
        "SELECT NULL IS TRUE",
        "SELECT NULL IS NOT FALSE",
    ]);
}

#[test]
fn is_unknown_requires_a_bool_coercible_operand() {
    assert_outcomes(&[
        (
            "SELECT 1.5 IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type FLOAT64 at [1:8]",
        ),
        (
            "SELECT [1] IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a) IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type STRUCT<a INT64> at [1:8]",
        ),
        (
            "SELECT b'a' IS NOT UNKNOWN",
            "Operand of IS NOT UNKNOWN must be coercible to BOOL, but has type BYTES at [1:8]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT 1 IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type INT64 at [1:8]",
        ),
        (
            "SELECT     1     IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type INT64 at [1:12]",
        ),
        (
            "SELECT (1) IS UNKNOWN",
            "Operand of IS UNKNOWN must be coercible to BOOL, but has type INT64 at [1:9]",
        ),
        (
            "SELECT TRUE IS UNKNOWN.b",
            "Cannot access field b on a value with type BOOL at [1:24]",
        ),
    ]);
    assert_resolves(&[
        "SELECT TRUE IS UNKNOWN",
        "SELECT NULL IS UNKNOWN",
        "SELECT NULL IS NOT UNKNOWN",
        "SELECT CAST(NULL AS BOOL) IS UNKNOWN",
        "SELECT (1 = 1) IS UNKNOWN",
        "SELECT TRUE IS UNKNOWN IS UNKNOWN",
    ]);
}

#[test]
fn is_distinct_from_lists_its_templated_signature() {
    let listing = |name: &str, args: &str, set: &str| {
        format!(
            "No matching signature for operator {name}\n  \
             Argument types: {args}\n  \
             Signature: T1 {name} T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {set}"
        )
    };
    let mut cases = Vec::new();
    for (sql, args, set) in [
        (
            "SELECT 1.5 IS DISTINCT FROM 'a'",
            "FLOAT64, STRING",
            "{DOUBLE, STRING}",
        ),
        (
            "SELECT b'a' IS DISTINCT FROM 'a'",
            "BYTES, STRING",
            "{STRING, BYTES}",
        ),
        (
            "SELECT DATE '2020-01-01' IS DISTINCT FROM 1",
            "DATE, INT64",
            "{INT64, DATE}",
        ),
        (
            "SELECT CAST(NULL AS STRING) IS DISTINCT FROM 1",
            "STRING, INT64",
            "{INT64, STRING}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM 'a'",
            "ARRAY<INT64>, STRING",
            "{STRING, ARRAY<INT64>}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM STRUCT(1 AS a)",
            "ARRAY<INT64>, STRUCT<a INT64>",
            "{ARRAY<INT64>, STRUCT<a INT64>}",
        ),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) IS DISTINCT FROM 'a'",
            "STRUCT<a INT64, b INT64, c INT64, ...>, STRING",
            "{STRING, STRUCT<a INT64, b INT64, c INT64, ...>}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM ['a']",
            "ARRAY<INT64>, ARRAY<STRING>",
            "{ARRAY<INT64>, ARRAY<STRING>}",
        ),
        (
            "SELECT CAST(NULL AS GEOGRAPHY) IS DISTINCT FROM 'a'",
            "GEOGRAPHY, STRING",
            "{STRING, GEOGRAPHY}",
        ),
    ] {
        cases.push((
            sql.to_string(),
            format!("{} at [1:8]", listing("IS DISTINCT FROM", args, set)),
        ));
        cases.push((
            sql.replace(" IS DISTINCT FROM ", " IS NOT DISTINCT FROM "),
            format!("{} at [1:8]", listing("IS NOT DISTINCT FROM", args, set)),
        ));
    }
    cases.push((
        "SELECT [1] IS NOT DISTINCT FROM [1.5]".to_string(),
        format!(
            "{} at [1:8]",
            listing(
                "IS NOT DISTINCT FROM",
                "ARRAY<INT64>, ARRAY<FLOAT64>",
                "{ARRAY<DOUBLE>, ARRAY<INT64>}",
            )
        ),
    ));
    assert_outcomes(&cases);

    let int_string = listing("IS DISTINCT FROM", "INT64, STRING", "{INT64, STRING}");
    assert_outcomes(&[
        (
            "SELECT 1 IS DISTINCT FROM 'a'",
            format!("{int_string} at [1:8]").as_str(),
        ),
        (
            "SELECT     1     IS DISTINCT FROM     'a'",
            format!("{int_string} at [1:12]").as_str(),
        ),
        (
            "SELECT (1) IS DISTINCT FROM ('a')",
            format!("{int_string} at [1:8]").as_str(),
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT 1 IS NOT DISTINCT FROM 'a'",
            format!(
                "{} at [1:8]",
                listing("IS NOT DISTINCT FROM", "INT64, STRING", "{INT64, STRING}")
            )
            .as_str(),
        ),
        (
            "SELECT [1] IS DISTINCT FROM [1]",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        (
            "SELECT [1] IS NOT DISTINCT FROM [1]",
            "IS NOT DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        (
            "SELECT STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a)",
            "IS DISTINCT FROM can't be used with arguments of type STRUCT",
        ),
    ]);
    assert_resolves(&[
        "SELECT 1 IS DISTINCT FROM NULL",
        "SELECT NULL IS DISTINCT FROM 1",
        "SELECT NULL IS DISTINCT FROM NULL",
        "SELECT NULL IS NOT DISTINCT FROM NULL",
        "SELECT 1 IS DISTINCT FROM 1.5",
    ]);
}

#[test]
fn comparison_is_not_defined_for_unorderable_types() {
    assert_outcomes(&[
        (
            "SELECT [1.5] < [1.5]",
            "Less than is not defined for arguments of type ARRAY<DOUBLE> at [1:8]",
        ),
        (
            "SELECT STRUCT(1.5 AS a) < STRUCT(1.5 AS a)",
            "Less than is not defined for arguments of type STRUCT<a DOUBLE> at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) < STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)",
            "Less than is not defined for arguments of type \
             STRUCT<a INT64, b INT64, c INT64, d INT64> at [1:8]",
        ),
        (
            "SELECT STRUCT(1 AS `a b`) < STRUCT(1 AS `a b`)",
            "Less than is not defined for arguments of type STRUCT<`a b` INT64> at [1:8]",
        ),
        (
            "SELECT STRUCT() < STRUCT()",
            "Less than is not defined for arguments of type STRUCT<> at [1:8]",
        ),
        (
            "SELECT STRUCT(STRUCT(1 AS a) AS b) < STRUCT(STRUCT(1 AS a) AS b)",
            "Less than is not defined for arguments of type STRUCT<b STRUCT<a INT64>> at [1:8]",
        ),
        (
            "SELECT [STRUCT(1 AS a)] = [STRUCT(1 AS a)]",
            "Equality is not defined for arguments of type ARRAY<STRUCT<a INT64>> at [1:8]",
        ),
        (
            "SELECT ARRAY<STRING>[] = ARRAY<STRING>[]",
            "Equality is not defined for arguments of type ARRAY<STRING> at [1:8]",
        ),
        (
            "SELECT STRUCT([1] AS a) = STRUCT([1] AS a)",
            "Equality is not defined for arguments of type STRUCT<a ARRAY<INT64>> at [1:8]",
        ),
        (
            "SELECT [1] != [1]",
            "Inequality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] <> [1]",
            "Inequality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] < [1]",
            "Less than is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] <= [1]",
            "Less than is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] > [1]",
            "Greater than is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [1] >= [1]",
            "Greater than is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT NULL = [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT CAST(NULL AS ARRAY<INT64>) = [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT [] = [1]",
            "Equality is not defined for arguments of type empty array at [1:8]",
        ),
        (
            "SELECT [] != ['a']",
            "Inequality is not defined for arguments of type empty array at [1:8]",
        ),
        (
            "SELECT [] < [1]",
            "Less than is not defined for arguments of type empty array at [1:8]",
        ),
        (
            "SELECT [] IN ([1])",
            "IN is not defined for arguments of type empty array at [1:11]",
        ),
        (
            "SELECT [] BETWEEN [1] AND [1]",
            "BETWEEN is not defined for arguments of type empty array at [1:11]",
        ),
        (
            "SELECT NULLIF([], ['a'])",
            "NULLIF is not defined for arguments of type empty array at [1:8]",
        ),
        (
            "SELECT [1] = []",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT ['a'] < []",
            "Less than is not defined for arguments of type ARRAY<STRING> at [1:8]",
        ),
        (
            "SELECT NULLIF([1], [])",
            "NULLIF is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT NULL BETWEEN [1] AND [1]",
            "BETWEEN is not defined for arguments of type ARRAY<INT64> at [1:13]",
        ),
        (
            "SELECT NULLIF(NULL, [1])",
            "NULLIF is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT NULL IN ([1])",
            "IN is not defined for arguments of type ARRAY<INT64> at [1:13]",
        ),
    ]);
    assert_outcomes(&[
        (
            "SELECT [1] = [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT     [1]     =     [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:12]",
        ),
        (
            "SELECT ([1]) = ([1])",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT 1 = 1 AND [1] = [1]",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:18]",
        ),
        (
            "SELECT NOT ([1] = [1])",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:13]",
        ),
        (
            "SELECT [1] BETWEEN [1] AND [1]",
            "BETWEEN is not defined for arguments of type ARRAY<INT64> at [1:12]",
        ),
        (
            "SELECT [1] NOT BETWEEN [1] AND [1]",
            "BETWEEN is not defined for arguments of type ARRAY<INT64> at [1:16]",
        ),
        (
            "SELECT [1] IN ([1])",
            "IN is not defined for arguments of type ARRAY<INT64> at [1:12]",
        ),
        (
            "SELECT [1] NOT IN ([1])",
            "IN is not defined for arguments of type ARRAY<INT64> at [1:16]",
        ),
        (
            "SELECT NULLIF([1], [1])",
            "NULLIF is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT arr = arr FROM nested",
            "Equality is not defined for arguments of type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT geo1 = geo1 FROM GeographyTable",
            "Equality is not defined for arguments of type GEOGRAPHY at [1:8]",
        ),
        (
            "SELECT geo1 < geo1 FROM GeographyTable",
            "Less than is not defined for arguments of type GEOGRAPHY at [1:8]",
        ),
        (
            "SELECT geo1 BETWEEN geo1 AND geo1 FROM GeographyTable",
            "BETWEEN is not defined for arguments of type GEOGRAPHY at [1:13]",
        ),
        (
            "SELECT geo1 IN (geo1) FROM GeographyTable",
            "IN is not defined for arguments of type GEOGRAPHY at [1:13]",
        ),
        (
            "SELECT NULLIF(geo1, geo1) FROM GeographyTable",
            "NULLIF is not defined for arguments of type GEOGRAPHY at [1:8]",
        ),
        (
            "SELECT json_col = json_col FROM JSONTable",
            "Equality is not defined for arguments of type JSON at [1:8]",
        ),
        (
            "SELECT json_col IN (json_col) FROM JSONTable",
            "IN is not defined for arguments of type JSON at [1:17]",
        ),
    ]);
    // A mismatched operand fails the signature before the type is checked.
    assert_outcomes(&[
        (
            "SELECT [1] = 1",
            "No matching signature for operator = for argument types: ARRAY<INT64>, INT64\n  \
             Signature: T1 = T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, ARRAY<INT64>} at [1:8]",
        ),
        (
            "SELECT NULLIF([1], 1)",
            "No matching signature for function NULLIF\n  \
             Argument types: ARRAY<INT64>, INT64\n  \
             Signature: NULLIF(T1, T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, ARRAY<INT64>} at [1:8]",
        ),
        (
            "SELECT [1] BETWEEN 1 AND 2",
            "No matching signature for operator BETWEEN\n  \
             Argument types: ARRAY<INT64>, INT64, INT64\n  \
             Signature: (T1) BETWEEN (T1) AND (T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, ARRAY<INT64>} at [1:12]",
        ),
        (
            "SELECT [1] IN (1)",
            "No matching signature for operator IN for argument types ARRAY<INT64> and {INT64} at [1:12]",
        ),
    ]);
}

#[test]
fn grouping_is_not_defined_for_ungroupable_types() {
    assert_outcomes(&[
        (
            "SELECT geo1 IS DISTINCT FROM geo1 FROM GeographyTable",
            "Grouping is not defined for arguments of type GEOGRAPHY at [1:8]",
        ),
        (
            "SELECT geo1 IS NOT DISTINCT FROM geo1 FROM GeographyTable",
            "Grouping is not defined for arguments of type GEOGRAPHY at [1:8]",
        ),
        (
            "SELECT json_col IS DISTINCT FROM json_col FROM JSONTable",
            "Grouping is not defined for arguments of type JSON at [1:8]",
        ),
        (
            "SELECT json_col IS NOT DISTINCT FROM json_col FROM JSONTable",
            "Grouping is not defined for arguments of type JSON at [1:8]",
        ),
    ]);
    let mut cases = Vec::new();
    for ty in [
        "ARRAY<GEOGRAPHY>",
        "STRUCT<a GEOGRAPHY>",
        "STRUCT<s STRUCT<g GEOGRAPHY>>",
        "ARRAY<JSON>",
    ] {
        cases.push((
            format!("SELECT CAST(NULL AS {ty}) IS DISTINCT FROM CAST(NULL AS {ty})"),
            format!("Grouping is not defined for arguments of type {ty} at [1:8]"),
        ));
    }
    assert_outcomes(&cases);
    assert_outcomes(&[(
        "SELECT NULL IS DISTINCT FROM CAST(NULL AS GEOGRAPHY)",
        "Grouping is not defined for arguments of type GEOGRAPHY at [1:8]",
    )]);
}
