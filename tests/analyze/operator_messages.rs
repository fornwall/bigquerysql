use bigquerysql::{AnalyzeOptions, Column, QueryParameters, SimpleCatalog, SimpleTable, Type};
use bigquerysql::{analyze, analyze_with};
use std::sync::Arc;

fn reject_in(sql: &str, catalog: &SimpleCatalog) -> (String, String) {
    super::rejection(sql, catalog)
}

fn reject(sql: &str) -> (String, String) {
    reject_in(sql, &SimpleCatalog::new())
}

fn assert_message(sql: &str, want: &str) {
    assert_eq!(reject(sql).0, want, "{sql}");
}

#[track_caller]
fn accepts(sqls: &[&str]) {
    for sql in sqls {
        analyze(sql, &SimpleCatalog::new())
            .unwrap_or_else(|e| panic!("{sql} should resolve, got {}", e.upstream_string()));
    }
}

#[test]
fn adding_a_string_to_a_bool_lists_every_registered_overload() {
    assert_message(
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
         Argument 1: Unable to coerce type STRING to expected type INTERVAL",
    );
}

#[test]
fn an_explicitly_cast_string_operand_reaches_the_signature_listing() {
    assert!(
        reject("SELECT CAST('2020-01-01' AS STRING) + 1")
            .0
            .starts_with(
                "No matching signature for operator +\n  \
                 Argument types: STRING, INT64\n  \
                 Signature: INT64 + INT64\n    \
                 Argument 1: Unable to coerce type STRING to expected type INT64"
            ),
        "an explicit cast is not a literal, so + lists its overloads instead of \
         refusing the literal conversion"
    );
    assert!(
        reject("SELECT CAST('2020-01-01' AS STRING) - 1")
            .0
            .starts_with(
                "No matching signature for operator -\n  \
                 Argument types: STRING, INT64\n  \
                 Signature: INT64 - INT64\n    \
                 Argument 1: Unable to coerce type STRING to expected type INT64\n  \
                 Signature: NUMERIC - NUMERIC"
            ),
        "- lists its own overloads in its own order, headed the same way + is"
    );
    assert_eq!(
        reject("SELECT CAST('2020-01-02' AS STRING) - CAST('2020-01-01' AS STRING)").0,
        reject("SELECT CAST('2020-01-01' AS STRING) - 1").0.replace(
            "Argument types: STRING, INT64",
            "Argument types: STRING, STRING"
        ),
        "a second STRING operand changes only the reported argument types",
    );
    assert_eq!(
        reject("SELECT CAST(NULL AS STRING) + 1").0,
        reject("SELECT CAST('2020-01-01' AS STRING) + 1").0,
        "a NULL cast to STRING is a STRING argument like any other",
    );
    for sql in [
        "SELECT CAST('2020-01-01' AS STRING) + 1",
        "SELECT CAST('2020-01-01' AS STRING) - 1",
        "SELECT CAST('2020-01-02' AS STRING) - CAST('2020-01-01' AS STRING)",
        "SELECT CAST(NULL AS STRING) + 1",
    ] {
        assert_eq!(reject(sql).1, "[at 1:8]", "{sql}");
    }
}

#[test]
fn not_over_an_int_names_its_one_bool_overload() {
    assert_message(
        "SELECT NOT 1",
        "No matching signature for operator NOT\n  \
         Argument types: INT64\n  \
         Signature: NOT (BOOL)\n    \
         Argument 1: Unable to coerce type INT64 to expected type BOOL",
    );
}

#[test]
fn bitwise_not_over_a_string_keeps_only_the_two_external_rows() {
    assert_message(
        "SELECT ~'a'",
        "No matching signature for operator ~\n  \
         Argument types: STRING\n  \
         Signature: ~(INT64)\n    \
         Argument 1: Unable to coerce type STRING to expected type INT64\n  \
         Signature: ~(BYTES)\n    \
         Argument 1: Unable to coerce type STRING to expected type BYTES",
    );
}

#[test]
fn a_shift_by_a_string_reports_its_second_argument() {
    assert_message(
        "SELECT 1 << 'a'",
        "No matching signature for operator <<\n  \
         Argument types: INT64, STRING\n  \
         Signature: INT64 << INT64\n    \
         Argument 2: Unable to coerce type STRING to expected type INT64\n  \
         Signature: BYTES << INT64\n    \
         Argument 1: Unable to coerce type INT64 to expected type BYTES",
    );
}

#[test]
fn comparing_a_date_with_a_bool_lists_sorted_type_names() {
    assert_message(
        "SELECT DATE '2020-01-01' < true",
        "No matching signature for operator < for argument types: DATE, BOOL\n  \
         Signature: T1 < T1\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {BOOL, DATE}",
    );
    for (sql, args) in [
        (
            "SELECT STRUCT(1 AS a) = STRUCT()",
            "STRUCT<a INT64>, STRUCT<>",
        ),
        (
            "SELECT STRUCT() = STRUCT(1 AS a)",
            "STRUCT<>, STRUCT<a INT64>",
        ),
    ] {
        assert_message(
            sql,
            &format!(
                "No matching signature for operator = for argument types: {args}\n  \
                 Signature: T1 = T1\n    \
                 Unable to find common supertype for templated argument <T1>\n      \
                 Input types for <T1>: {{STRUCT<>, STRUCT<a INT64>}}"
            ),
        );
    }
}

#[test]
fn like_against_an_int_uses_the_inline_headline_despite_concrete_overloads() {
    assert_message(
        "SELECT 'a' LIKE 1",
        "No matching signature for operator LIKE for argument types: STRING, INT64\n  \
         Signature: STRING LIKE STRING\n    \
         Argument 2: Unable to coerce type INT64 to expected type STRING\n  \
         Signature: BYTES LIKE BYTES\n    \
         Argument 1: Unable to coerce type STRING to expected type BYTES",
    );
}

#[test]
fn between_is_templated_but_takes_the_two_line_headline() {
    let (message, position) = reject("SELECT 1 BETWEEN 'a' AND true");
    assert_eq!(
        message,
        "No matching signature for operator BETWEEN\n  \
         Argument types: INT64, STRING, BOOL\n  \
         Signature: (T1) BETWEEN (T1) AND (T1)\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, BOOL, STRING}"
    );
    assert_eq!(position, "[at 1:10]");
}

#[test]
fn case_rejections_list_every_argument_type() {
    let (message, position) = reject("SELECT CASE WHEN 1 THEN 2 END");
    assert_eq!(
        message,
        "No matching signature for operator CASE; all WHEN argument types must be BOOL but \
         found: INT64; actual argument types (WHEN THEN) ELSE: (INT64 INT64) NULL"
    );
    assert_eq!(position, "[at 1:8]");
    assert_message(
        "SELECT CASE WHEN true THEN 1 ELSE 'a' END",
        "No matching signature for operator CASE; all THEN/ELSE arguments must be coercible \
         to a common type but found: INT64, STRING; actual argument types (WHEN THEN) ELSE: \
         (BOOL INT64) STRING",
    );
    assert_message(
        "SELECT CASE 1 WHEN 'a' THEN 2 END",
        "No matching signature for operator CASE\n  Argument types: INT64, STRING, INT64, NULL",
    );
}

#[test]
fn the_bitwise_pre_resolution_constraints_bypass_the_signature_block() {
    assert_message(
        "SELECT 1 & 'a'",
        "Bitwise operator & requires two integer/BYTES arguments of the same type, \
         but saw INT64 and STRING",
    );
    assert_message(
        "SELECT 1.5 & 1",
        "Bitwise operator & requires two integer/BYTES arguments of the same type, \
         but saw DOUBLE and INT64",
    );
    assert_message(
        "SELECT 'a' << 1",
        "The first argument to bitwise operator << must be an integer or BYTES but saw STRING",
    );
}

#[test]
fn in_and_like_any_name_the_value_against_the_set_of_list_types() {
    let (message, position) = reject("SELECT 1 IN ('a')");
    assert_eq!(
        message,
        "No matching signature for operator IN for argument types literal INT64 and {STRING}"
    );
    assert_eq!(position, "[at 1:10]");
    assert_message(
        "SELECT 1 IN ('a', 2, 'a')",
        "No matching signature for operator IN for argument types literal INT64 and \
         {INT64, STRING}",
    );
    assert_message(
        "SELECT [] IN ([1], 'a')",
        "No matching signature for operator IN for argument types empty array and \
         {STRING, ARRAY<INT64>}",
    );
    let (message, position) = reject("SELECT 'a' LIKE ANY ([], 1)");
    assert_eq!(
        message,
        "No matching signature for operator LIKE ANY|SOME for argument types literal STRING and \
         {INT64, []}"
    );
    assert_eq!(position, "[at 1:12]");
    assert_message(
        "SELECT 1.5 LIKE ANY UNNEST(['a'])",
        "No matching signature for operator LIKE ANY|SOME UNNEST for argument types: FLOAT64, \
         ARRAY<STRING>",
    );
}

#[test]
fn a_repeated_parameter_is_parenthesized_in_an_infix_signature() {
    assert_message(
        "SELECT 1 AND 2",
        "No matching signature for operator AND\n  \
         Argument types: INT64, INT64\n  \
         Signature: BOOL AND ([BOOL, ...])\n    \
         Argument 1: Unable to coerce type INT64 to expected type BOOL",
    );
}

#[test]
fn a_bytes_operand_against_a_string_literal_carries_the_b_prefix_hint() {
    assert_message(
        "SELECT b'abc' LIKE '%abc%'",
        "No matching signature for operator LIKE for argument types: BYTES, STRING. \
         STRING and BYTES are different types that are not directly comparable. \
         To write a BYTES literal, use a b-prefixed literal such as b'bytes value'\n  \
         Signature: STRING LIKE STRING\n    \
         Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
         Signature: BYTES LIKE BYTES\n    \
         Argument 2: Unable to coerce type STRING to expected type BYTES",
    );
    assert_message(
        "SELECT b'abc' LIKE CAST('%abc%' AS STRING)",
        "No matching signature for operator LIKE for argument types: BYTES, STRING\n  \
         Signature: STRING LIKE STRING\n    \
         Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
         Signature: BYTES LIKE BYTES\n    \
         Argument 2: Unable to coerce type STRING to expected type BYTES",
    );
}

#[test]
fn multiply_and_divide_list_the_rows_the_service_lists() {
    assert_message(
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
         Argument 1: Unable to coerce type STRING to expected type INT64",
    );
    assert!(
        reject("SELECT 'a' / true").0.starts_with(
            "No matching signature for operator /\n  \
             Argument types: STRING, BOOL\n  \
             Signature: FLOAT64 / FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64"
        ),
        "/ leads with the FLOAT64 row * does not have"
    );
}

#[test]
fn unary_minus_keeps_five_rows_and_coerces_into_none_of_them() {
    assert_message(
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
         Argument 1: Unable to coerce type STRING to expected type INTERVAL",
    );
}

#[test]
fn the_accept_side_is_unchanged() {
    accepts(&[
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
    ]);
}

#[test]
fn the_timestamp_from_unix_family_is_refused_at_its_name() {
    for name in [
        "TIMESTAMP_FROM_UNIX_SECONDS",
        "TIMESTAMP_FROM_UNIX_MILLIS",
        "TIMESTAMP_FROM_UNIX_MICROS",
    ] {
        let refusal = format!("Function {name} is not yet implemented");
        for written in [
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
        ] {
            assert_message(&written, &refusal);
        }
        assert_eq!(reject(&format!("SELECT {name}(1)")).1, "", "{name}");
        assert_message(
            &format!("SELECT 1 + 'a', {name}(1)"),
            "Could not cast literal \"a\" to type DATE",
        );
        assert_message(
            &format!("SELECT nosuchcolumn, {name}(1)"),
            "Unrecognized name: nosuchcolumn",
        );
    }
    for name in ["TIMESTAMP_SECONDS", "TIMESTAMP_MILLIS", "TIMESTAMP_MICROS"] {
        let sql = format!("SELECT {name}(1)");
        analyze(&sql, &SimpleCatalog::new())
            .unwrap_or_else(|e| panic!("{sql} should resolve, got {}", e.upstream_string()));
    }
}

#[test]
fn a_bare_subscript_on_a_scalar_lists_its_argument_types() {
    assert_eq!(
        reject("SELECT 'abc'[0]"),
        (
            "No matching signature for operator SUBSCRIPT\n  Argument types: STRING, INT64"
                .to_string(),
            "[at 1:8]".to_string()
        )
    );
}

#[test]
fn the_subscript_rejections_keep_upstreams_order_names_and_positions() {
    let cases = [
        (
            "SELECT 'abc'[offset(0)]",
            "Subscript access using [offset()] is not supported on values of type STRING",
            "[at 1:13]",
        ),
        (
            "SELECT 'abc'[OFFSET(0,1)]",
            "Subscript access using [OFFSET()] on value of type STRING only support one argument",
            "[at 1:14]",
        ),
        (
            "SELECT 'abc'[OFFSET(nosuch)]",
            "Unrecognized name: nosuch",
            "[at 1:21]",
        ),
        (
            "SELECT STRUCT(1 AS a)[OFFSET(0,1)]",
            "Subscript access using [OFFSET()] on structs only supports one argument",
            "[at 1:23]",
        ),
        (
            "SELECT STRUCT(1 AS a)[offset()]",
            "Subscript access using [offset()] on structs only supports one argument",
            "[at 1:23]",
        ),
        (
            "SELECT STRUCT(1 AS a)[KEY(nosuch)]",
            "Unrecognized name: nosuch",
            "[at 1:27]",
        ),
        (
            "SELECT STRUCT(1 AS a)[KEY(0)]",
            "Field access must be OFFSET, SAFE_OFFSET, ORDINAL or SAFE_ORDINAL.",
            "[at 1:23]",
        ),
        (
            "SELECT STRUCT(1.0 AS a)[OFFSET(5)]",
            "Field offset 5 is out of bounds in STRUCT<a DOUBLE>",
            "[at 1:25]",
        ),
        (
            "SELECT STRUCT(1 AS `a b`)[OFFSET(5)]",
            "Field offset 5 is out of bounds in STRUCT<`a b` INT64>",
            "[at 1:27]",
        ),
        (
            "SELECT STRUCT(1 AS a)[ORDINAL(-9223372036854775808)]",
            "Field ordinal -9223372036854775808 is out of bounds in STRUCT<a INT64>",
            "[at 1:23]",
        ),
    ];
    for (sql, message, position) in cases {
        assert_eq!(
            reject(sql),
            (message.to_string(), position.to_string()),
            "{sql}"
        );
    }
}

#[test]
fn the_subscript_wrappers_answer_for_their_safe_spellings_too() {
    for (name, kind, argument) in [
        ("OFFSET", "array", "position"),
        ("ORDINAL", "array", "position"),
        ("SAFE_OFFSET", "array", "position"),
        ("SAFE_ORDINAL", "array", "position"),
        ("KEY", "map", "key"),
        ("SAFE_KEY", "map", "key"),
    ] {
        assert_message(
            &format!("SELECT {name}(0)"),
            &format!(
                "{name} is not a function. It can only be used for {kind} element access \
                 using {kind}[{name}({argument})]"
            ),
        );
    }
    let error = analyze("SELECT SAFE.OFFSET(0)", &SimpleCatalog::new())
        .expect_err("BigQuery answers `Function not found: OFFSET`");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Function not found: OFFSET [at 1:8]",
        "a `SAFE.` prefix must not reach the wrapper guard"
    );
}

#[test]
fn an_untyped_empty_array_matches_any_parameter() {
    accepts(&[
        "SELECT 'a' LIKE ANY UNNEST([])",
        "SELECT b'a' LIKE ALL UNNEST([])",
    ]);
    let error = analyze("SELECT ABS([])", &SimpleCatalog::new())
        .expect_err("the matcher accepts the untyped literal and the conversion refuses it");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Could not cast literal [] to type INT64 [at 1:12]"
    );
}

#[test]
fn extracts_string_literal_constraint_skips_an_explicit_cast() {
    assert_message(
        "SELECT EXTRACT(YEAR FROM 'abc')",
        "EXTRACT does not support literal STRING arguments",
    );
    assert_message(
        "SELECT EXTRACT(YEAR FROM CAST('2020-01-01' AS STRING))",
        "No matching signature for function EXTRACT for argument types: DATE_TIME_PART FROM \
         STRING\n  \
         Signature: EXTRACT(DATE_TIME_PART FROM DATE)\n    \
         Argument 1: Unable to coerce type STRING to expected type DATE\n  \
         Signature: EXTRACT(DATE_TIME_PART FROM TIMESTAMP [AT TIME ZONE STRING])\n    \
         Argument 1: Unable to coerce type STRING to expected type TIMESTAMP\n  \
         Signature: EXTRACT(DATE_TIME_PART FROM DATETIME)\n    \
         Argument 1: Unable to coerce type STRING to expected type DATETIME\n  \
         Signature: EXTRACT(DATE_TIME_PART FROM TIME)\n    \
         Argument 1: Unable to coerce type STRING to expected type TIME\n  \
         Signature: EXTRACT(DATE_TIME_PART FROM INTERVAL)\n    \
         Argument 1: Unable to coerce type STRING to expected type INTERVAL",
    );
}

#[test]
fn the_concat_operator_lists_all_three_overloads() {
    assert_message(
        "SELECT b'a' || 'b'",
        "No matching signature for operator ||\n  \
         Argument types: BYTES, STRING\n  \
         Signature: STRING || ([STRING, ...])\n    \
         Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
         Signature: BYTES || ([BYTES, ...])\n    \
         Argument 2: Unable to coerce type STRING to expected type BYTES\n  \
         Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
         Argument 1: expected array type but found BYTES",
    );
    assert_eq!(reject("SELECT b'a' || 'b'").1, "[at 1:8]");
    assert_eq!(reject("SELECT b'a' || 'b' || 'c'").1, "[at 1:8]");

    assert!(
        reject("SELECT 'a' || 'b' || b'c'")
            .0
            .contains("Argument 3: Unable to coerce type BYTES to expected type STRING")
    );
}

#[test]
fn the_templated_array_slot_has_two_distinct_rejections() {
    let supertype = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                     Unable to find common supertype for templated argument <T1>\n      \
                     Input types for <T1>: {INT64, STRING}";
    assert!(reject("SELECT [1] || ['a']").0.ends_with(supertype));
    assert!(reject("SELECT ['a'] || [1]").0.ends_with(supertype));

    let inferred = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                    Unable to coerce type ARRAY<INT64> to inferred array type \
                    ARRAY<FLOAT64> for argument <array<T1>>";
    assert!(reject("SELECT [1] || [1.5]").0.ends_with(inferred));
    assert!(reject("SELECT [1.5] || [1]").0.ends_with(inferred));

    assert!(
        reject("SELECT [x] || [y] FROM (SELECT 1 AS x, 2.5 AS y)")
            .0
            .ends_with(inferred)
    );
    assert!(
        reject("SELECT [x] || [y] FROM (SELECT 'a' AS x, b'b' AS y)")
            .0
            .ends_with(
                "Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {STRING, BYTES}"
            )
    );

    assert!(
        reject("SELECT [1] || [2] || 'a'")
            .0
            .ends_with("Argument 3: expected array type but found STRING")
    );
    assert!(
        reject("SELECT STRUCT(1 AS a) || 'b'")
            .0
            .ends_with("Argument 1: expected array type but found STRUCT<a INT64>")
    );
    assert!(
        reject("SELECT JSON '1' || 'b'")
            .0
            .ends_with("Argument 1: expected array type but found JSON")
    );
}

#[test]
fn the_concat_operators_untyped_arguments_follow_upstreams_order() {
    accepts(&[
        "SELECT 'a' || 'b'",
        "SELECT b'a' || b'b'",
        "SELECT 1 || 'a'",
        "SELECT true || 'x'",
        "SELECT [1] || [2] || [3]",
        "SELECT [] || [1]",
        "SELECT [1] || []",
        "SELECT [] || []",
        "SELECT [NULL] || [1]",
        "SELECT CAST(NULL AS STRING) || 'a'",
    ]);
    assert_message(
        "SELECT b'a' || NULL",
        "Operands of || cannot be literal NULL",
    );
    assert_eq!(reject("SELECT b'a' || NULL").1, "[at 1:16]");
    assert!(reject("SELECT NULL || b'a' || 'c'").0.starts_with(
        "No matching signature for operator ||\n  Argument types: NULL, BYTES, STRING"
    ));
    assert!(
        reject("SELECT ['a'] || [] || [1]")
            .0
            .contains("Argument types: ARRAY<STRING>, [], ARRAY<INT64>")
    );
}

#[test]
fn diagnostic_type_sets_merge_expressions_but_keep_literals_and_parameters_apart() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    let reject_with_p = |sql: &str| {
        analyze_with(sql, &SimpleCatalog::new(), &options)
            .expect_err("BigQuery rejects this")
            .upstream_string()
    };

    assert!(
        reject_with_p("SELECT COALESCE(@p, x, 1) FROM (SELECT 'a' AS x)")
            .ends_with("Input types for <T1>: {INT64, STRING, STRING} [at 1:8]")
    );
    assert!(
        reject("SELECT COALESCE(x, y, 1) FROM (SELECT 'a' AS x, 'b' AS y)")
            .0
            .ends_with("Input types for <T1>: {INT64, STRING}")
    );
    assert!(
        reject_with_p("SELECT 1 BETWEEN @p AND x FROM (SELECT 'a' AS x)")
            .ends_with("Input types for <T1>: {INT64, STRING, STRING} [at 1:10]")
    );
    assert!(
        reject("SELECT COALESCE(ARRAY<INT64>[], [1], 'a')")
            .0
            .ends_with("Input types for <T1>: {STRING, ARRAY<INT64>, ARRAY<INT64>}")
    );

    for (sql, want) in [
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
        let got = reject(sql).0;
        assert!(got.ends_with(want), "{sql}\n  got {got}");
    }

    assert!(
        reject_with_p("SELECT [@p] || [x] || [1] FROM (SELECT 'a' AS x)")
            .ends_with("Input types for <T1>: {INT64, STRING} [at 1:8]")
    );
}

#[test]
fn a_large_diagnostic_type_set_lists_each_type_once_in_kind_order() {
    assert_eq!(
        reject(
            "SELECT COALESCE(1, TRUE, 'x', b'x', DATE '2020-01-01', \
             TIME '12:00:00', 1, TRUE)"
        )
        .0,
        "No matching signature for function COALESCE\n  \
         Argument types: INT64, BOOL, STRING, BYTES, DATE, TIME, INT64, BOOL\n  \
         Signature: COALESCE([T1, ...])\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, BOOL, STRING, BYTES, DATE, TIME}"
    );
}

#[test]
fn the_literal_null_rejection_runs_after_the_call_resolves() {
    for (sql, want) in [
        ("SELECT 1 / NULL", "Operands of / cannot be literal NULL"),
        ("SELECT NULL + NULL", "Operands of + cannot be literal NULL"),
        (
            "SELECT NUMERIC '1' + NULL",
            "Operands of + cannot be literal NULL",
        ),
        (
            "SELECT 'a' LIKE NULL",
            "Operands of LIKE cannot be literal NULL",
        ),
        (
            "SELECT 'a' NOT LIKE NULL",
            "Operands of NOT LIKE cannot be literal NULL",
        ),
        ("SELECT 1 & NULL", "Operands of & cannot be literal NULL"),
        ("SELECT 'a' = NULL", "Operands of = cannot be literal NULL"),
        (
            "SELECT b'a' >= NULL",
            "Operands of >= cannot be literal NULL",
        ),
        ("SELECT +NULL", "Operands of + cannot be literal NULL"),
        ("SELECT ~NULL", "Operands of ~ cannot be literal NULL"),
        ("SELECT NOT NULL", "Operands of NOT cannot be literal NULL"),
    ] {
        assert_message(sql, want);
    }

    for (sql, want) in [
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
    ] {
        let got = reject(sql).0;
        assert!(got.starts_with(want), "{sql}\n  got {got}");
    }
    assert_message(
        "SELECT 1 LIKE NULL",
        "No matching signature for operator LIKE for argument types: INT64, NULL\n  \
         Signature: STRING LIKE STRING\n    \
         Argument 1: Unable to coerce type INT64 to expected type STRING\n  \
         Signature: BYTES LIKE BYTES\n    \
         Argument 1: Unable to coerce type INT64 to expected type BYTES",
    );
    assert!(
        reject("SELECT 1 NOT LIKE NULL")
            .0
            .starts_with("No matching signature for operator LIKE for argument types: INT64, NULL")
    );
    assert_message(
        "SELECT b'a' & NULL",
        "Bitwise operator & requires two integer/BYTES arguments of the same type, \
         but saw BYTES and INT64",
    );
    assert_message(
        "SELECT NULL & 'a'",
        "Bitwise operator & requires two integer/BYTES arguments of the same type, \
         but saw INT64 and STRING",
    );
    assert!(
        reject("SELECT CAST(NULL AS INT64) + b'a'")
            .0
            .starts_with("No matching signature for operator +\n  Argument types: INT64, BYTES")
    );
    assert_eq!(reject("SELECT NULL + 1").1, "[at 1:8]");
    assert_eq!(reject("SELECT NULL + NULL").1, "[at 1:8]");
    assert_eq!(reject("SELECT 'a' LIKE NULL").1, "[at 1:17]");
    assert_eq!(reject("SELECT 1 + (NULL)").1, "[at 1:13]");
    assert_eq!(reject("SELECT ((NULL))+1").1, "[at 1:10]");
    assert_eq!(reject("SELECT (1) + ((NULL))").1, "[at 1:16]");
    assert_eq!(reject("SELECT -(NULL)").1, "[at 1:10]");
    assert_eq!(reject("SELECT +(NULL)").1, "[at 1:10]");
    assert_eq!(reject("SELECT 'a' || (NULL)").1, "[at 1:16]");
}

#[test]
fn the_bitwise_constraints_spell_a_composite_operand_in_full() {
    for (sql, want) in [
        (
            "SELECT [1] & 1",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw ARRAY<INT64> and INT64",
        ),
        (
            "SELECT STRUCT(1 AS a) & 1",
            "Bitwise operator & requires two integer/BYTES arguments of the same type, \
             but saw STRUCT<a INT64> and INT64",
        ),
        (
            "SELECT [1] << 1",
            "The first argument to bitwise operator << must be an integer or BYTES \
             but saw ARRAY<INT64>",
        ),
        (
            "SELECT 1.5 << 1",
            "The first argument to bitwise operator << must be an integer or BYTES but saw DOUBLE",
        ),
    ] {
        assert_message(sql, want);
    }
}

#[test]
fn unary_plus_spells_its_operand_with_short_type_name() {
    for (sql, want) in [
        (
            "SELECT +STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)",
            "Operands of + must be numeric type but was \
             STRUCT<a INT64, b INT64, c INT64, ...>",
        ),
        (
            "SELECT +STRUCT(1 AS `sel ect`)",
            "Operands of + must be numeric type but was STRUCT<`sel ect` INT64>",
        ),
        (
            "SELECT +[1]",
            "Operands of + must be numeric type but was ARRAY<INT64>",
        ),
        (
            "SELECT +'abc'",
            "Operands of + must be numeric type but was STRING",
        ),
        (
            "SELECT +(('abc'))",
            "Operands of + must be numeric type but was STRING",
        ),
    ] {
        assert_message(sql, want);
    }
    assert_eq!(reject("SELECT +[1]").1, "[at 1:9]");
    assert_eq!(reject("SELECT +NULL").1, "[at 1:9]");
    assert_eq!(reject("SELECT +(('abc'))").1, "[at 1:11]");
}

#[test]
fn the_is_predicates_answer_from_their_registered_signatures() {
    for (sql, ty) in [
        ("SELECT 1 IS TRUE", "INT64"),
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
    ] {
        assert_message(
            sql,
            &format!(
                "No matching signature for operator IS TRUE\n  \
                 Argument types: {ty}\n  \
                 Signature: (BOOL) IS TRUE\n    \
                 Argument 1: Unable to coerce type {ty} to expected type BOOL"
            ),
        );
    }
    for sql in ["SELECT 1 IS FALSE", "SELECT 1 IS NOT FALSE"] {
        assert_message(
            sql,
            "No matching signature for operator IS FALSE\n  \
             Argument types: INT64\n  \
             Signature: (BOOL) IS FALSE\n    \
             Argument 1: Unable to coerce type INT64 to expected type BOOL",
        );
    }
    assert_message(
        "SELECT 1 IS NOT TRUE",
        "No matching signature for operator IS TRUE\n  \
         Argument types: INT64\n  \
         Signature: (BOOL) IS TRUE\n    \
         Argument 1: Unable to coerce type INT64 to expected type BOOL",
    );

    assert_eq!(reject("SELECT 1 IS TRUE").1, "[at 1:8]");
    assert_eq!(reject("SELECT     1     IS TRUE").1, "[at 1:12]");
    assert_eq!(reject("SELECT (1) IS TRUE").1, "[at 1:8]");

    accepts(&[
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
fn is_unknown_gates_its_operand_before_the_call_it_shares_with_is_null() {
    for (sql, op, ty) in [
        ("SELECT 1 IS UNKNOWN", "IS UNKNOWN", "INT64"),
        ("SELECT 1.5 IS UNKNOWN", "IS UNKNOWN", "FLOAT64"),
        ("SELECT [1] IS UNKNOWN", "IS UNKNOWN", "ARRAY<INT64>"),
        (
            "SELECT STRUCT(1 AS a) IS UNKNOWN",
            "IS UNKNOWN",
            "STRUCT<a INT64>",
        ),
        ("SELECT b'a' IS NOT UNKNOWN", "IS NOT UNKNOWN", "BYTES"),
    ] {
        assert_message(
            sql,
            &format!("Operand of {op} must be coercible to BOOL, but has type {ty}"),
        );
    }

    assert_eq!(reject("SELECT 1 IS UNKNOWN").1, "[at 1:8]");
    assert_eq!(reject("SELECT     1     IS UNKNOWN").1, "[at 1:12]");
    assert_eq!(reject("SELECT (1) IS UNKNOWN").1, "[at 1:9]");

    accepts(&[
        "SELECT TRUE IS UNKNOWN",
        "SELECT NULL IS UNKNOWN",
        "SELECT NULL IS NOT UNKNOWN",
        "SELECT CAST(NULL AS BOOL) IS UNKNOWN",
        "SELECT (1 = 1) IS UNKNOWN",
        "SELECT TRUE IS UNKNOWN IS UNKNOWN",
    ]);
    let (message, at) = reject("SELECT TRUE IS UNKNOWN.b");
    assert_eq!(message, "Cannot access field b on a value with type BOOL");
    assert_eq!(at, "[at 1:24]");
}

#[test]
fn is_distinct_from_answers_from_its_templated_signature() {
    let listing = |negated: bool, args: &str, set: &str| {
        let name = if negated {
            "IS NOT DISTINCT FROM"
        } else {
            "IS DISTINCT FROM"
        };
        format!(
            "No matching signature for operator {name}\n  \
             Argument types: {args}\n  \
             Signature: T1 {name} T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {set}"
        )
    };
    for (sql, args, set) in [
        (
            "SELECT 1 IS DISTINCT FROM 'a'",
            "INT64, STRING",
            "{INT64, STRING}",
        ),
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
    ] {
        assert_message(sql, &listing(false, args, set));
        let negated = sql.replace(" IS DISTINCT FROM ", " IS NOT DISTINCT FROM ");
        assert_message(&negated, &listing(true, args, set));
    }

    assert_eq!(reject("SELECT 1 IS DISTINCT FROM 'a'").1, "[at 1:8]");
    assert_eq!(
        reject("SELECT     1     IS DISTINCT FROM     'a'").1,
        "[at 1:12]"
    );
    assert_eq!(reject("SELECT (1) IS DISTINCT FROM ('a')").1, "[at 1:8]");

    accepts(&[
        "SELECT 1 IS DISTINCT FROM NULL",
        "SELECT NULL IS DISTINCT FROM 1",
        "SELECT NULL IS DISTINCT FROM NULL",
        "SELECT NULL IS NOT DISTINCT FROM NULL",
        "SELECT 1 IS DISTINCT FROM 1.5",
    ]);

    for sql in [
        "SELECT JSON '1' IS DISTINCT FROM JSON '1'",
        "SELECT JSON '1' IS NOT DISTINCT FROM JSON '1'",
    ] {
        assert_message(sql, "Grouping is not defined for arguments of type JSON");
    }

    for (sql, reply) in [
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
    ] {
        assert_message(sql, reply);
    }
    assert_message(
        "SELECT [1] IS DISTINCT FROM ['a']",
        "No matching signature for operator IS DISTINCT FROM\n  \
         Argument types: ARRAY<INT64>, ARRAY<STRING>\n  \
         Signature: T1 IS DISTINCT FROM T1\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {ARRAY<INT64>, ARRAY<STRING>}",
    );
    assert_message(
        "SELECT [1] IS NOT DISTINCT FROM [1.5]",
        "No matching signature for operator IS NOT DISTINCT FROM\n  \
         Argument types: ARRAY<INT64>, ARRAY<FLOAT64>\n  \
         Signature: T1 IS NOT DISTINCT FROM T1\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {ARRAY<DOUBLE>, ARRAY<INT64>}",
    );
}

fn composite_catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "kinds",
        vec![
            Column::new("g", Type::Geography),
            Column::new("j", Type::Json),
            Column::new("arr", Type::Array(Arc::new(Type::Int64))),
        ],
    ))
}

fn reject_in_catalog(sql: &str) -> (String, String) {
    reject_in(sql, &composite_catalog())
}

#[test]
fn is_not_defined_for_arguments_of_type() {
    for (sql, ty) in [
        ("SELECT [1.5] < [1.5]", "ARRAY<DOUBLE>"),
        (
            "SELECT STRUCT(1.5 AS a) < STRUCT(1.5 AS a)",
            "STRUCT<a DOUBLE>",
        ),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) < STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)",
            "STRUCT<a INT64, b INT64, c INT64, d INT64>",
        ),
        (
            "SELECT STRUCT(1 AS `a b`) < STRUCT(1 AS `a b`)",
            "STRUCT<`a b` INT64>",
        ),
        ("SELECT STRUCT() < STRUCT()", "STRUCT<>"),
        (
            "SELECT STRUCT(STRUCT(1 AS a) AS b) < STRUCT(STRUCT(1 AS a) AS b)",
            "STRUCT<b STRUCT<a INT64>>",
        ),
        (
            "SELECT [STRUCT(1 AS a)] = [STRUCT(1 AS a)]",
            "ARRAY<STRUCT<a INT64>>",
        ),
        ("SELECT ARRAY<STRING>[] = ARRAY<STRING>[]", "ARRAY<STRING>"),
        (
            "SELECT STRUCT([1] AS a) = STRUCT([1] AS a)",
            "STRUCT<a ARRAY<INT64>>",
        ),
    ] {
        let (message, _) = reject(sql);
        assert!(
            message.ends_with(&format!(" is not defined for arguments of type {ty}")),
            "{sql}: {message}"
        );
    }

    for (sql, want) in [
        ("SELECT [1] = [1]", "Equality … ARRAY<INT64>"),
        ("SELECT [1] != [1]", "Inequality … ARRAY<INT64>"),
        ("SELECT [1] <> [1]", "Inequality … ARRAY<INT64>"),
        ("SELECT [1] < [1]", "Less than … ARRAY<INT64>"),
        ("SELECT [1] <= [1]", "Less than … ARRAY<INT64>"),
        ("SELECT [1] > [1]", "Greater than … ARRAY<INT64>"),
        ("SELECT [1] >= [1]", "Greater than … ARRAY<INT64>"),
        ("SELECT [1] BETWEEN [1] AND [1]", "BETWEEN … ARRAY<INT64>"),
        (
            "SELECT [1] NOT BETWEEN [1] AND [1]",
            "BETWEEN … ARRAY<INT64>",
        ),
        ("SELECT [1] IN ([1])", "IN … ARRAY<INT64>"),
        ("SELECT [1] NOT IN ([1])", "IN … ARRAY<INT64>"),
        ("SELECT NULLIF([1], [1])", "NULLIF … ARRAY<INT64>"),
        ("SELECT NULL = [1]", "Equality … ARRAY<INT64>"),
        (
            "SELECT CAST(NULL AS ARRAY<INT64>) = [1]",
            "Equality … ARRAY<INT64>",
        ),
        ("SELECT [] = [1]", "Equality … empty array"),
        ("SELECT [] != ['a']", "Inequality … empty array"),
        ("SELECT [] < [1]", "Less than … empty array"),
        ("SELECT [] IN ([1])", "IN … empty array"),
        ("SELECT [] BETWEEN [1] AND [1]", "BETWEEN … empty array"),
        ("SELECT NULLIF([], ['a'])", "NULLIF … empty array"),
        ("SELECT [1] = []", "Equality … ARRAY<INT64>"),
        ("SELECT ['a'] < []", "Less than … ARRAY<STRING>"),
        ("SELECT NULLIF([1], [])", "NULLIF … ARRAY<INT64>"),
        ("SELECT NULL BETWEEN [1] AND [1]", "BETWEEN … ARRAY<INT64>"),
        ("SELECT NULLIF(NULL, [1])", "NULLIF … ARRAY<INT64>"),
        ("SELECT NULL IN ([1])", "IN … ARRAY<INT64>"),
    ] {
        let (label, ty) = want.split_once(" … ").expect("a label and a type");
        assert_eq!(
            reject(sql).0,
            format!("{label} is not defined for arguments of type {ty}"),
            "{sql}"
        );
    }

    for (sql, want) in [
        ("SELECT g = g FROM kinds", "Equality … GEOGRAPHY"),
        ("SELECT g < g FROM kinds", "Less than … GEOGRAPHY"),
        ("SELECT g BETWEEN g AND g FROM kinds", "BETWEEN … GEOGRAPHY"),
        ("SELECT g IN (g) FROM kinds", "IN … GEOGRAPHY"),
        ("SELECT NULLIF(g, g) FROM kinds", "NULLIF … GEOGRAPHY"),
        ("SELECT j = j FROM kinds", "Equality … JSON"),
        ("SELECT j IN (j) FROM kinds", "IN … JSON"),
        ("SELECT arr = arr FROM kinds", "Equality … ARRAY<INT64>"),
    ] {
        let (label, ty) = want.split_once(" … ").expect("a label and a type");
        assert_eq!(
            reject_in_catalog(sql).0,
            format!("{label} is not defined for arguments of type {ty}"),
            "{sql}"
        );
    }

    for (sql, at) in [
        ("SELECT [1] = [1]", "[at 1:8]"),
        ("SELECT     [1]     =     [1]", "[at 1:12]"),
        ("SELECT ([1]) = ([1])", "[at 1:8]"),
        ("SELECT 1 = 1 AND [1] = [1]", "[at 1:18]"),
        ("SELECT NOT ([1] = [1])", "[at 1:13]"),
        ("SELECT [1] BETWEEN [1] AND [1]", "[at 1:12]"),
        ("SELECT [1] NOT BETWEEN [1] AND [1]", "[at 1:16]"),
        ("SELECT [1] IN ([1])", "[at 1:12]"),
        ("SELECT [1] NOT IN ([1])", "[at 1:16]"),
        ("SELECT NULLIF([1], [1])", "[at 1:8]"),
    ] {
        assert_eq!(reject(sql).1, at, "{sql}");
    }

    assert_message(
        "SELECT [1] = 1",
        "No matching signature for operator = for argument types: ARRAY<INT64>, INT64\n  \
         Signature: T1 = T1\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, ARRAY<INT64>}",
    );
    assert_message(
        "SELECT NULLIF([1], 1)",
        "No matching signature for function NULLIF\n  \
         Argument types: ARRAY<INT64>, INT64\n  \
         Signature: NULLIF(T1, T1)\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, ARRAY<INT64>}",
    );
    assert_message(
        "SELECT [1] BETWEEN 1 AND 2",
        "No matching signature for operator BETWEEN\n  \
         Argument types: ARRAY<INT64>, INT64, INT64\n  \
         Signature: (T1) BETWEEN (T1) AND (T1)\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {INT64, ARRAY<INT64>}",
    );
    assert_message(
        "SELECT [1] IN (1)",
        "No matching signature for operator IN for argument types ARRAY<INT64> and {INT64}",
    );
    assert_eq!(
        reject("SELECT STRUCT(1 AS a) = NULL"),
        (
            "Operands of = cannot be literal NULL".to_string(),
            "[at 1:25]".to_string()
        )
    );
}

#[test]
fn grouping_is_not_defined_for_arguments_of_type() {
    for (sql, ty) in [
        ("SELECT g IS DISTINCT FROM g FROM kinds", "GEOGRAPHY"),
        ("SELECT g IS NOT DISTINCT FROM g FROM kinds", "GEOGRAPHY"),
        ("SELECT j IS DISTINCT FROM j FROM kinds", "JSON"),
        ("SELECT j IS NOT DISTINCT FROM j FROM kinds", "JSON"),
    ] {
        assert_eq!(
            reject_in_catalog(sql),
            (
                format!("Grouping is not defined for arguments of type {ty}"),
                "[at 1:8]".to_string()
            ),
            "{sql}"
        );
    }

    for ty in [
        "ARRAY<GEOGRAPHY>",
        "STRUCT<a GEOGRAPHY>",
        "STRUCT<s STRUCT<g GEOGRAPHY>>",
        "ARRAY<JSON>",
    ] {
        let sql = format!("SELECT CAST(NULL AS {ty}) IS DISTINCT FROM CAST(NULL AS {ty})");
        assert_eq!(
            reject(&sql).0,
            format!("Grouping is not defined for arguments of type {ty}"),
            "{sql}"
        );
    }

    assert_message(
        "SELECT CAST(NULL AS GEOGRAPHY) IS DISTINCT FROM 'a'",
        "No matching signature for operator IS DISTINCT FROM\n  \
         Argument types: GEOGRAPHY, STRING\n  \
         Signature: T1 IS DISTINCT FROM T1\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {STRING, GEOGRAPHY}",
    );
    assert_message(
        "SELECT NULL IS DISTINCT FROM CAST(NULL AS GEOGRAPHY)",
        "Grouping is not defined for arguments of type GEOGRAPHY",
    );
}
