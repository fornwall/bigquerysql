use super::{assert_divergences, assert_outcomes, assert_outcomes_against, resolved};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn float_literal_resolves_to_float64() {
    for (sql, value) in [
        ("SELECT 1.5 AS f", "Float64(1.5)"),
        ("SELECT 1. AS f", "Float64(1.0)"),
        ("SELECT .5 AS f", "Float64(0.5)"),
        ("SELECT 1.5e3 AS f", "Float64(1500.0)"),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("f := $query.f#1 [FLOAT64]")
                && dump.contains(&format!("Literal({value}) [FLOAT64]")),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn integer_literals_fold_their_sign_and_refuse_overflow() {
    for (sql, literal) in [
        ("SELECT -1.5 AS n", "Literal(Float64(-1.5)) [FLOAT64]"),
        ("SELECT -0x1F AS n", "Literal(Int64(-31)) [INT64]"),
        (
            "SELECT -9223372036854775808 AS n",
            "Literal(Int64(-9223372036854775808)) [INT64]",
        ),
        (
            "SELECT -x FROM t",
            "$unary_minus(ColumnRef(t.x#1) [INT64]) [INT64]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(literal), "for `{sql}`:\n{dump}");
    }
    assert_outcomes(&[
        (
            "SELECT -9223372036854775809",
            "Invalid integer literal: -9223372036854775809 at [1:8]",
        ),
        (
            "SELECT 9223372036854775808",
            "Invalid integer literal: 9223372036854775808 at [1:8]",
        ),
        (
            "SELECT 0xFFFFFFFFFFFFFFFF",
            "Invalid hex integer literal: 0xFFFFFFFFFFFFFFFF at [1:8]",
        ),
        (
            "SELECT -0xFFFFFFFFFFFFFFFF",
            "Invalid hex integer literal: -0xFFFFFFFFFFFFFFFF at [1:8]",
        ),
    ]);
}

#[test]
fn decimal_operands_keep_the_widest_decimal_type() {
    for (sql, ty) in [
        (
            "SELECT CAST(1 AS NUMERIC) + CAST(2 AS NUMERIC) AS n",
            "NUMERIC",
        ),
        ("SELECT CAST(1 AS NUMERIC) - 2 AS n", "NUMERIC"),
        ("SELECT 1 * CAST(2 AS BIGNUMERIC) AS n", "BIGNUMERIC"),
        (
            "SELECT CAST(1 AS BIGNUMERIC) + CAST(2 AS NUMERIC) AS n",
            "BIGNUMERIC",
        ),
        (
            "SELECT CAST(1 AS NUMERIC) / CAST(2 AS NUMERIC) AS n",
            "NUMERIC",
        ),
        ("SELECT CAST(1 AS BIGNUMERIC) / 2 AS n", "BIGNUMERIC"),
        ("SELECT 1 / 2 AS n", "FLOAT64"),
        ("SELECT IFNULL(CAST(1 AS NUMERIC), 2) AS n", "NUMERIC"),
        (
            "SELECT COALESCE(CAST(1 AS BIGNUMERIC), CAST(2 AS NUMERIC)) AS n",
            "BIGNUMERIC",
        ),
        (
            "SELECT CASE WHEN true THEN CAST(1 AS NUMERIC) ELSE 2 END AS n",
            "NUMERIC",
        ),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("n := $query.n#1 [{ty}]")),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn a_float_literal_reaching_a_decimal_reparses_its_written_image() {
    for (sql, decimal) in [
        ("SELECT CAST(1 AS NUMERIC) + 1.5 AS n", "Decimal(\"1.5\")"),
        (
            "SELECT CASE WHEN true THEN CAST(1 AS NUMERIC) ELSE 1.5 END AS n",
            "Decimal(\"1.5\")",
        ),
        ("SELECT [CAST(1 AS BIGNUMERIC), 1.1]", "Decimal(\"1.1\")"),
        (
            "SELECT [CAST(1 AS NUMERIC), 99999999999999999999999999999.999999999]",
            "Decimal(\"99999999999999999999999999999.999999999\")",
        ),
        ("SELECT [CAST(1 AS BIGNUMERIC), -1.1]", "Decimal(\"-1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), - 1.1]", "Decimal(\"-1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), (1.1)]", "Decimal(\"1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), .11e1]", "Decimal(\"1.1\")"),
        // Spellings of one double keep their own images, whichever resolves first.
        (
            "SELECT CAST(1 AS NUMERIC) + 1.0000000005 AS a, 1.00000000049999999 AS b",
            "Literal(Decimal(\"1.000000001\")) [NUMERIC]",
        ),
        (
            "SELECT 1.00000000049999999 AS b, CAST(1 AS NUMERIC) + 1.0000000005 AS a",
            "Literal(Decimal(\"1.000000001\")) [NUMERIC]",
        ),
        (
            "SELECT CAST(0 AS NUMERIC) + 99999999999999999999999999999.999999999 AS a, 1e29 AS b",
            "Literal(Decimal(\"99999999999999999999999999999.999999999\")) [NUMERIC]",
        ),
        (
            "SELECT 1e29 AS b, CAST(0 AS NUMERIC) + 99999999999999999999999999999.999999999 AS a",
            "Literal(Decimal(\"99999999999999999999999999999.999999999\")) [NUMERIC]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(decimal), "for `{sql}`:\n{dump}");
    }
    let colliding = resolved(
        "SELECT [CAST(1 AS BIGNUMERIC), 1.1, \
         1.1000000000000000888178419700125232338905334472656250]",
    );
    assert!(
        colliding.contains("Decimal(\"1.1\")")
            && colliding.contains("Decimal(\"1.10000000000000008881784197001252323389\")"),
        "{colliding}"
    );
}

#[test]
fn a_float_literal_without_a_decimal_value_is_unsupported() {
    // BigQuery raises an unpositioned evaluation error, which a coercion cannot raise.
    let ours = |image: &str, target: &str| {
        format!(
            "unsupported: the literal {image} has no {target} value; the service answers \
             `Invalid {target} value: {image}` with no position, GoogleSQL raising it as an \
             evaluation error (`public/numeric_value.cc`'s `MakeEvalError`, propagated verbatim \
             by `analyzer/function_resolver.cc`'s literal coercion), and an unpositioned \
             sentence is `product/post_resolver/`'s to raise, which a coercion that cannot \
             finish never reaches"
        )
    };
    assert_divergences(&[
        (
            "SELECT x FROM UNNEST([CAST(1 AS NUMERIC), 1e40]) x",
            &ours("1e40", "NUMERIC"),
            "Invalid NUMERIC value: 1e40",
        ),
        (
            "SELECT [CAST(NULL AS BIGNUMERIC), 1e300]",
            &ours("1e300", "BIGNUMERIC"),
            "Invalid BIGNUMERIC value: 1e300",
        ),
    ]);
}

#[test]
fn a_float64_literal_to_a_catalog_float32_is_unsupported() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "floats",
        vec![Column::new("f", Type::Float32)],
    ));
    let refusal = "unsupported: coercing a FLOAT64 literal to FLOAT32 (no FLOAT32 value model; \
                   the type is not BigQuery's and is only reachable through a catalog column)";
    assert_outcomes_against(
        &catalog,
        &[
            ("SELECT f = 1.5 FROM floats", refusal),
            ("INSERT INTO floats VALUES (1.5)", refusal),
            ("UPDATE floats SET f = 1.5 WHERE true", refusal),
            ("SELECT IF(true, f, 1.5) FROM floats", refusal),
            ("SELECT [f, 1.5] FROM floats", refusal),
            ("SELECT f FROM floats UNION ALL SELECT 1.5", refusal),
        ],
    );
}

#[test]
fn operands_coerce_to_the_type_their_signature_unifies_on() {
    for (sql, call) in [
        (
            "SELECT x = 1.5 AS v FROM t",
            "$equal(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(1.5)) [FLOAT64]) [BOOL]",
        ),
        (
            "SELECT x + 1.5 AS v FROM t",
            "$add(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(1.5)) [FLOAT64]) [FLOAT64]",
        ),
        (
            "SELECT 1 / 2 AS v",
            "$divide(Literal(Float64(1.0)) [FLOAT64], Literal(Float64(2.0)) [FLOAT64]) [FLOAT64]",
        ),
        (
            "SELECT 1 BETWEEN x AND 2.5 AS v FROM t",
            "$between(Literal(Float64(1.0)) [FLOAT64], Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [BOOL]",
        ),
        (
            "SELECT x IN (1, 2.5) AS v FROM t",
            "$in(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(1.0)) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [BOOL]",
        ),
        (
            "SELECT x IS DISTINCT FROM 2.5 AS v FROM t",
            "$is_distinct_from(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [BOOL]",
        ),
        (
            "SELECT CASE WHEN true THEN x ELSE 2.5 END AS v FROM t",
            "$case_no_value(Literal(Bool(true)) [BOOL], Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [FLOAT64]",
        ),
        (
            "SELECT CASE x WHEN 2.5 THEN 1 END AS v FROM t",
            "$case_with_value(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64], Literal(Int64(1)) [INT64], Literal(Null) [INT64]) [INT64]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn a_string_literal_folds_into_a_temporal_slot() {
    for (sql, call) in [
        (
            "SELECT d = '2020-01-01' FROM dated",
            "$equal(ColumnRef(dated.d#1) [DATE], Literal(Date(18262)) [DATE]) [BOOL]",
        ),
        (
            "SELECT '2020-01-01' + 1",
            "$add(Literal(Date(18262)) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
        (
            "SELECT 1 + '2020-01-01'",
            "$add(Literal(Int64(1)) [INT64], Literal(Date(18262)) [DATE]) [DATE]",
        ),
        (
            "SELECT '2020-01-02' - '2020-01-01'",
            "$subtract(Literal(Date(18263)) [DATE], Literal(Date(18262)) [DATE]) [INTERVAL]",
        ),
        (
            "SELECT '2020-01-01 00:00:00+00' = TIMESTAMP '2020-01-01 00:00:00+00'",
            "$equal(Literal(Timestamp(1577836800000000000000)) [TIMESTAMP], \
             Literal(Timestamp(1577836800000000000000), has_explicit_type) [TIMESTAMP]) [BOOL]",
        ),
        (
            "SELECT '2020-01-01 10:00:00' = DATETIME '2020-01-01 10:00:00'",
            "$equal(Literal(Datetime { days: 18262, nanos: 36000000000000 }) [DATETIME], \
             Literal(Datetime { days: 18262, nanos: 36000000000000 }, has_explicit_type) \
             [DATETIME]) [BOOL]",
        ),
        (
            "SELECT '10:00:00' = TIME '10:00:00'",
            "$equal(Literal(Time(36000000000000)) [TIME], \
             Literal(Time(36000000000000), has_explicit_type) [TIME]) [BOOL]",
        ),
        (
            "SELECT ARRAY<DATE>['2020-01-01']",
            "Literal(Array([Date(18262)]), has_explicit_type) [ARRAY<DATE>]",
        ),
        (
            "SELECT STRUCT<DATE>('2020-01-01')",
            "Literal(Struct([Date(18262)]), has_explicit_type) [STRUCT<DATE>]",
        ),
        (
            "INSERT INTO dated (d) VALUES ('2020-01-01')",
            "value: Literal(Date(18262)) [DATE]",
        ),
        (
            "UPDATE dated SET d = '2020-01-01' WHERE true",
            "set_value: Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT '2020-1-1' = DATE '2020-01-01'",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT d IN ('2020-01-01') FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT d BETWEEN '2020-01-01' AND '2020-12-31' FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT CASE WHEN true THEN d ELSE '2020-01-01' END FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT [d, '2020-01-01'] FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT IFNULL(d, '2020-01-01') FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT COALESCE(d, '2020-01-01') FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT CASE d WHEN '2020-01-01' THEN 1 END FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
        (
            "SELECT GREATEST(d, '2020-01-01') FROM dated",
            "Literal(Date(18262)) [DATE]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(call), "for `{sql}`:\n{dump}");
    }
    assert_outcomes(&[
        (
            "SELECT d = s FROM dated",
            "No matching signature for operator = for argument types: DATE, STRING\n  Signature: \
             T1 = T1\n    Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRING, DATE} at [1:8]",
        ),
        (
            "SELECT 1 - '2020-01-01'",
            "No matching signature for operator -\n  Argument types: INT64, STRING\n  Signature: \
             INT64 - INT64\n    Argument 2: Unable to coerce type STRING to expected type \
             INT64\n  Signature: NUMERIC - NUMERIC\n    Argument 2: Unable to coerce type STRING \
             to expected type NUMERIC\n  Signature: BIGNUMERIC - BIGNUMERIC\n    Argument 2: \
             Unable to coerce type STRING to expected type BIGNUMERIC\n  Signature: FLOAT64 - \
             FLOAT64\n    Argument 2: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: DATE - INT64\n    Argument 1: Unable to coerce type INT64 to expected \
             type DATE\n  Signature: DATE - DATE\n    Argument 1: Unable to coerce type INT64 to \
             expected type DATE\n  Signature: TIMESTAMP - TIMESTAMP\n    Argument 1: Unable to \
             coerce type INT64 to expected type TIMESTAMP\n  Signature: DATETIME - DATETIME\n    \
             Argument 1: Unable to coerce type INT64 to expected type DATETIME\n  Signature: TIME \
             - TIME\n    Argument 1: Unable to coerce type INT64 to expected type TIME\n  \
             Signature: TIMESTAMP - INTERVAL\n    Argument 1: Unable to coerce type INT64 to \
             expected type TIMESTAMP\n  Signature: DATE - INTERVAL\n    Argument 1: Unable to \
             coerce type INT64 to expected type DATE\n  Signature: DATETIME - INTERVAL\n    \
             Argument 1: Unable to coerce type INT64 to expected type DATETIME\n  Signature: \
             INTERVAL - INTERVAL\n    Argument 1: Unable to coerce type INT64 to expected type \
             INTERVAL at [1:8]",
        ),
        (
            "SELECT '2020-01-01' + '2020-01-02'",
            "No matching signature for operator +\n  Argument types: STRING, STRING\n  Signature: \
             INT64 + INT64\n    Argument 1: Unable to coerce type STRING to expected type \
             INT64\n  Signature: FLOAT64 + FLOAT64\n    Argument 1: Unable to coerce type STRING \
             to expected type FLOAT64\n  Signature: NUMERIC + NUMERIC\n    Argument 1: Unable to \
             coerce type STRING to expected type NUMERIC\n  Signature: BIGNUMERIC + \
             BIGNUMERIC\n    Argument 1: Unable to coerce type STRING to expected type \
             BIGNUMERIC\n  Signature: DATE + INT64\n    Argument 2: Unable to coerce type STRING \
             to expected type INT64\n  Signature: INT64 + DATE\n    Argument 1: Unable to coerce \
             type STRING to expected type INT64\n  Signature: TIMESTAMP + INTERVAL\n    Argument \
             2: Unable to coerce type STRING to expected type INTERVAL\n  Signature: INTERVAL + \
             TIMESTAMP\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: DATE + INTERVAL\n    Argument 2: Unable to coerce type STRING to expected \
             type INTERVAL\n  Signature: INTERVAL + DATE\n    Argument 1: Unable to coerce type \
             STRING to expected type INTERVAL\n  Signature: DATETIME + INTERVAL\n    Argument 2: \
             Unable to coerce type STRING to expected type INTERVAL\n  Signature: INTERVAL + \
             DATETIME\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: INTERVAL + INTERVAL\n    Argument 1: Unable to coerce type STRING to \
             expected type INTERVAL at [1:8]",
        ),
        (
            "SELECT '2020-01-01' + 1.5",
            "No matching signature for operator +\n  Argument types: STRING, FLOAT64\n  Signature: \
             INT64 + INT64\n    Argument 1: Unable to coerce type STRING to expected type \
             INT64\n  Signature: FLOAT64 + FLOAT64\n    Argument 1: Unable to coerce type STRING \
             to expected type FLOAT64\n  Signature: NUMERIC + NUMERIC\n    Argument 1: Unable to \
             coerce type STRING to expected type NUMERIC\n  Signature: BIGNUMERIC + \
             BIGNUMERIC\n    Argument 1: Unable to coerce type STRING to expected type \
             BIGNUMERIC\n  Signature: DATE + INT64\n    Argument 2: Unable to coerce type FLOAT64 \
             to expected type INT64\n  Signature: INT64 + DATE\n    Argument 1: Unable to coerce \
             type STRING to expected type INT64\n  Signature: TIMESTAMP + INTERVAL\n    Argument \
             2: Unable to coerce type FLOAT64 to expected type INTERVAL\n  Signature: INTERVAL + \
             TIMESTAMP\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: DATE + INTERVAL\n    Argument 2: Unable to coerce type FLOAT64 to \
             expected type INTERVAL\n  Signature: INTERVAL + DATE\n    Argument 1: Unable to \
             coerce type STRING to expected type INTERVAL\n  Signature: DATETIME + INTERVAL\n    \
             Argument 2: Unable to coerce type FLOAT64 to expected type INTERVAL\n  Signature: \
             INTERVAL + DATETIME\n    Argument 1: Unable to coerce type STRING to expected type \
             INTERVAL\n  Signature: INTERVAL + INTERVAL\n    Argument 1: Unable to coerce type \
             STRING to expected type INTERVAL at [1:8]",
        ),
        (
            "SELECT '2020-01-01' * 1",
            "No matching signature for operator *\n  Argument types: STRING, INT64\n  Signature: \
             INT64 * INT64\n    Argument 1: Unable to coerce type STRING to expected type \
             INT64\n  Signature: FLOAT64 * FLOAT64\n    Argument 1: Unable to coerce type STRING \
             to expected type FLOAT64\n  Signature: NUMERIC * NUMERIC\n    Argument 1: Unable to \
             coerce type STRING to expected type NUMERIC\n  Signature: BIGNUMERIC * \
             BIGNUMERIC\n    Argument 1: Unable to coerce type STRING to expected type \
             BIGNUMERIC\n  Signature: INTERVAL * INT64\n    Argument 1: Unable to coerce type \
             STRING to expected type INTERVAL\n  Signature: INT64 * INTERVAL\n    Argument 1: \
             Unable to coerce type STRING to expected type INT64 at [1:8]",
        ),
        (
            "SELECT '2020-01-01' / 1",
            "No matching signature for operator /\n  Argument types: STRING, INT64\n  Signature: \
             FLOAT64 / FLOAT64\n    Argument 1: Unable to coerce type STRING to expected type \
             FLOAT64\n  Signature: NUMERIC / NUMERIC\n    Argument 1: Unable to coerce type \
             STRING to expected type NUMERIC\n  Signature: BIGNUMERIC / BIGNUMERIC\n    Argument \
             1: Unable to coerce type STRING to expected type BIGNUMERIC\n  Signature: INTERVAL / \
             INT64\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL at \
             [1:8]",
        ),
        (
            "SELECT s + 1 FROM dated",
            "No matching signature for operator +\n  Argument types: STRING, INT64\n  Signature: \
             INT64 + INT64\n    Argument 1: Unable to coerce type STRING to expected type \
             INT64\n  Signature: FLOAT64 + FLOAT64\n    Argument 1: Unable to coerce type STRING \
             to expected type FLOAT64\n  Signature: NUMERIC + NUMERIC\n    Argument 1: Unable to \
             coerce type STRING to expected type NUMERIC\n  Signature: BIGNUMERIC + \
             BIGNUMERIC\n    Argument 1: Unable to coerce type STRING to expected type \
             BIGNUMERIC\n  Signature: DATE + INT64\n    Argument 1: Unable to coerce type STRING \
             to expected type DATE\n  Signature: INT64 + DATE\n    Argument 1: Unable to coerce \
             type STRING to expected type INT64\n  Signature: TIMESTAMP + INTERVAL\n    Argument \
             1: Unable to coerce type STRING to expected type TIMESTAMP\n  Signature: INTERVAL + \
             TIMESTAMP\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: DATE + INTERVAL\n    Argument 1: Unable to coerce type STRING to expected \
             type DATE\n  Signature: INTERVAL + DATE\n    Argument 1: Unable to coerce type \
             STRING to expected type INTERVAL\n  Signature: DATETIME + INTERVAL\n    Argument 1: \
             Unable to coerce type STRING to expected type DATETIME\n  Signature: INTERVAL + \
             DATETIME\n    Argument 1: Unable to coerce type STRING to expected type INTERVAL\n  \
             Signature: INTERVAL + INTERVAL\n    Argument 1: Unable to coerce type STRING to \
             expected type INTERVAL at [1:8]",
        ),
        (
            "SELECT CASE WHEN true THEN d ELSE s END FROM dated",
            "No matching signature for operator CASE; all THEN/ELSE arguments must be coercible to \
             a common type but found: DATE, STRING; actual argument types (WHEN THEN) ELSE: (BOOL \
             DATE) STRING at [1:8]",
        ),
        (
            "SELECT [d, s] FROM dated",
            "Array elements of types {STRING, DATE} do not have a common supertype at [1:8]",
        ),
        (
            "SELECT IFNULL(d, s) FROM dated",
            "No matching signature for function IFNULL\n  Argument types: DATE, STRING\n  \
             Signature: IFNULL(T1, T1)\n    Unable to find common supertype for templated \
             argument <T1>\n      Input types for <T1>: {STRING, DATE} at [1:8]",
        ),
        (
            "SELECT CASE d WHEN s THEN 1 END FROM dated",
            "No matching signature for operator CASE\n  Argument types: DATE, STRING, INT64, NULL \
             at [1:8]",
        ),
    ]);
}

#[test]
fn an_unparseable_literal_is_refused_at_the_literal() {
    // A parenthesized operand reports the literal inside it.
    assert_outcomes(&[
        (
            "SELECT 'abc' + 1",
            r#"Could not cast literal "abc" to type DATE at [1:8]"#,
        ),
        (
            "SELECT '2020-01-01 00:00:00' + 1",
            r#"Could not cast literal "2020-01-01 00:00:00" to type DATE at [1:8]"#,
        ),
        (
            "SELECT 'abc' = DATE '2020-01-01'",
            r#"Could not cast literal "abc" to type DATE at [1:8]"#,
        ),
        (
            "SELECT ' 2020-01-01 ' = DATE '2020-01-01'",
            r#"Could not cast literal " 2020-01-01 " to type DATE at [1:8]"#,
        ),
        (
            "SELECT '10000-01-01' = DATE '2020-01-01'",
            r#"Could not cast literal "10000-01-01" to type DATE at [1:8]"#,
        ),
        (
            "SELECT 'abc' = TIME '10:00:00'",
            r#"Could not cast literal "abc" to type TIME at [1:8]"#,
        ),
        (
            "SELECT '10:00:00.123456789' = TIME '10:00:00'",
            r#"Could not cast literal "10:00:00.123456789" to type TIME at [1:8]"#,
        ),
        (
            "SELECT ARRAY<DATE>['abc']",
            r#"Could not cast literal "abc" to type DATE at [1:20]"#,
        ),
        (
            "SELECT STRUCT<DATE>('abc')",
            r#"Could not cast literal "abc" to type DATE at [1:21]"#,
        ),
        (
            "SELECT ('abc') + 1",
            r#"Could not cast literal "abc" to type DATE at [1:9]"#,
        ),
        (
            "SELECT COALESCE(DATE '2020-01-01', 'abc')",
            r#"Could not cast literal "abc" to type DATE at [1:36]"#,
        ),
        (
            "SELECT TIME('10:00:00')",
            r#"Could not cast literal "10:00:00" to type TIMESTAMP at [1:13]"#,
        ),
        (
            "SELECT STRUCT(DATE '2020-01-01') = STRUCT('abc')",
            r#"Could not cast literal {"abc"} to type STRUCT<DATE> at [1:36]"#,
        ),
    ]);
}

#[test]
fn struct_supertype_is_fieldwise_and_keeps_only_dominant_names() {
    let make_struct = resolved(
        "SELECT IF(TRUE, STRUCT(x AS a), STRUCT(1.5 AS b)) \
         FROM (SELECT 1 AS x)",
    );
    assert!(make_struct.contains(
        "if(Literal(Bool(true)) [BOOL], MakeStruct(Cast(ColumnRef($subquery1.x#1) [INT64]) \
         [FLOAT64]) [STRUCT<a FLOAT64>], Literal(Struct([Float64(1.5)])) \
         [STRUCT<a FLOAT64>]) [STRUCT<a FLOAT64>]"
    ));

    let nested = resolved("SELECT [STRUCT(NULL AS x), STRUCT(STRUCT(1 AS leaked) AS x)]");
    assert!(nested.contains("[ARRAY<STRUCT<x STRUCT<INT64>>>]"));
    assert!(!nested.contains("leaked"));
}
