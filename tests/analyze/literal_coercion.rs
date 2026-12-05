use super::{
    analyzed, assert_analysis_error, assert_service_replies_with_evidence, assert_unsupported, err,
    resolved,
};
use bigquerysql::analyze;
use bigquerysql::{Column, Error, SimpleCatalog, SimpleTable, Type};

#[test]
fn float_literal_resolves_to_float64() {
    for (sql, value) in [
        ("SELECT 1.5 AS f", "Float64(1.5)"),
        ("SELECT 1. AS f", "Float64(1.0)"),
        ("SELECT .5 AS f", "Float64(0.5)"),
        ("SELECT 1.5e3 AS f", "Float64(1500.0)"),
    ] {
        let out = resolved(sql);
        assert!(out.contains("f := $query.f#1 [FLOAT64]"), "{sql}:\n{out}");
        assert!(
            out.contains(&format!("Literal({value}) [FLOAT64]")),
            "{sql}: expected {value}, got\n{out}"
        );
    }
}

#[test]
fn division_is_float64() {
    assert!(resolved("SELECT 7 / 2 AS q").contains("$divide"));
    assert!(resolved("SELECT 7 / 2 AS q").contains("q := $query.q#1 [FLOAT64]"));
}

#[test]
fn numeric_arithmetic_keeps_the_decimal_type() {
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
    ] {
        let out = resolved(sql);
        assert!(
            out.contains(&format!("n := $query.n#1 [{ty}]")),
            "{sql}: expected {ty}, got\n{out}"
        );
    }
    for sql in [
        "SELECT CAST(1 AS NUMERIC) + 1.5 AS n",
        "SELECT CASE WHEN true THEN CAST(1 AS NUMERIC) ELSE 1.5 END AS n",
    ] {
        let out = resolved(sql);
        assert!(
            out.contains("n := $query.n#1 [NUMERIC]") && out.contains("Decimal(\"1.5\")"),
            "the service accepts `{sql}` (dry run, 2026-08-04), and the FLOAT64 literal arrives \
             as a NUMERIC re-parsed from the digits `1.5` were written with; got\n{out}"
        );
    }
}

#[test]
fn a_float_literal_reaching_a_decimal_is_reparsed_from_the_digits_it_was_written_with() {
    for (sql, decimal) in [
        ("SELECT [CAST(1 AS BIGNUMERIC), 1.1]", "Decimal(\"1.1\")"),
        (
            "SELECT [CAST(1 AS NUMERIC), 99999999999999999999999999999.999999999]",
            "Decimal(\"99999999999999999999999999999.999999999\")",
        ),
        ("SELECT [CAST(1 AS BIGNUMERIC), -1.1]", "Decimal(\"-1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), - 1.1]", "Decimal(\"-1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), (1.1)]", "Decimal(\"1.1\")"),
        ("SELECT [CAST(1 AS BIGNUMERIC), .11e1]", "Decimal(\"1.1\")"),
    ] {
        let out = resolved(sql);
        assert!(
            out.contains(decimal),
            "the service answers `SELECT x FROM UNNEST([CAST(1 AS BIGNUMERIC), 1.1]) x` with 1 \
             and 1.1, and the NUMERIC twin with 99999999999999999999999999999.999999999 (real \
             queries, 2026-08-04) -- neither of which is what the double these images denote \
             converts to; wanted {decimal} from `{sql}`, got\n{out}"
        );
    }

    assert_unsupported(&["SELECT [CAST(1 AS NUMERIC), 1e40]"]);

    let colliding = resolved(
        "SELECT [CAST(1 AS BIGNUMERIC), 1.1, \
         1.1000000000000000888178419700125232338905334472656250]",
    );
    assert!(
        colliding.contains("Decimal(\"1.1\")")
            && colliding.contains("Decimal(\"1.10000000000000008881784197001252323389\")"),
        "both spellings parse to the same double, but per-occurrence literal IDs must retain \
         each image through BIGNUMERIC coercion; got\n{colliding}"
    );
}

#[test]
fn a_float64_literal_narrowing_to_a_catalog_float32_column_stays_unsupported() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "floats",
        vec![Column::new("f", Type::Float32)],
    ));
    for sql in [
        "SELECT f = 1.5 FROM floats",
        "INSERT INTO floats VALUES (1.5)",
        "UPDATE floats SET f = 1.5 WHERE true",
        "SELECT IF(true, f, 1.5) FROM floats",
        "SELECT [f, 1.5] FROM floats",
        "SELECT f FROM floats UNION ALL SELECT 1.5",
    ] {
        match analyze(sql, &catalog) {
            Err(Error::Unsupported { feature }) => assert_eq!(
                feature,
                "coercing a FLOAT64 literal to FLOAT32 (no FLOAT32 value model; the type is not \
                 BigQuery's and is only reachable through a catalog column)",
                "`{sql}`: the literal must reach the FLOAT32 slot and be refused for the value \
                 model, not be told there is no matching signature"
            ),
            other => panic!("`{sql}`: expected the FLOAT32 value-model refusal, got {other:?}"),
        }
    }
}

#[test]
fn numeric_supertype_governs_templated_results() {
    for (sql, ty) in [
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
        let out = resolved(sql);
        assert!(
            out.contains(&format!("n := $query.n#1 [{ty}]")),
            "{sql}: expected {ty}, got\n{out}"
        );
    }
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
        let out = resolved(sql);
        assert!(out.contains(call), "{sql}: expected\n  {call}\ngot\n{out}");
    }
}

#[test]
fn a_string_literal_carries_its_value_into_a_temporal_slot() {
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
    ] {
        let out = resolved(sql);
        assert!(
            out.contains(call),
            "{sql}: BigQuery accepts this (dry run 2026-08-01); \
             upstream folds the STRING literal into\n  {call}\ngot\n{out}"
        );
    }

    for sql in [
        "SELECT d IN ('2020-01-01') FROM dated",
        "SELECT d BETWEEN '2020-01-01' AND '2020-12-31' FROM dated",
        "SELECT CASE WHEN true THEN d ELSE '2020-01-01' END FROM dated",
        "SELECT [d, '2020-01-01'] FROM dated",
        "SELECT IFNULL(d, '2020-01-01') FROM dated",
        "SELECT COALESCE(d, '2020-01-01') FROM dated",
        "SELECT CASE d WHEN '2020-01-01' THEN 1 END FROM dated",
        "SELECT GREATEST(d, '2020-01-01') FROM dated",
    ] {
        assert!(
            resolved(sql).contains("Literal(Date(18262)) [DATE]"),
            "{sql}: every unification site folds the literal the same way\n{}",
            resolved(sql)
        );
    }

    assert_analysis_error(&[
        "SELECT d = s FROM dated",
        "SELECT 1 - '2020-01-01'",
        "SELECT '2020-01-01' + '2020-01-02'",
        "SELECT '2020-01-01' + 1.5",
        "SELECT '2020-01-01' * 1",
        "SELECT '2020-01-01' / 1",
        "SELECT s + 1 FROM dated",
        "SELECT CASE WHEN true THEN d ELSE s END FROM dated",
        "SELECT [d, s] FROM dated",
        "SELECT IFNULL(d, s) FROM dated",
        "SELECT CASE d WHEN s THEN 1 END FROM dated",
    ]);
}

#[test]
fn a_string_literal_that_does_not_parse_answers_the_services_positioned_sentence() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT 'abc' + 1",
                r#"Could not cast literal "abc" to type DATE at [1:8]"#,
            ),
            (
                "SELECT '2020-01-01 00:00:00' + 1",
                r#"Could not cast literal "2020-01-01 00:00:00" to type DATE at [1:8]"#,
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
        ],
        "the service's own answer (dry runs 2026-08-01, the parenthesized row \
         2026-08-12), position included: every site hands the coercion the written \
         operand's span, and a parenthesized operand reports the literal inside it",
    );

    assert!(
        resolved("SELECT '2020-1-1' = DATE '2020-01-01'").contains("Literal(Date(18262)) [DATE]"),
        "a lenient month/day image is one the service accepts, not one that needs a position"
    );
}

#[test]
fn a_struct_literal_conversion_failure_names_the_whole_value() {
    assert_service_replies_with_evidence(
        &[(
            "SELECT STRUCT(DATE '2020-01-01') = STRUCT('abc')",
            "Could not cast literal {\"abc\"} to type STRUCT<DATE> at [1:36]",
        )],
        "BigQuery dry run 2026-08-12: the diagnostic names the whole struct literal",
    );
}

#[test]
fn a_literal_null_operand_is_rejected_at_the_operand_it_was_written_at() {
    for (sql, message) in [
        ("SELECT 1 + NULL", "Operands of + cannot be literal NULL"),
        ("SELECT 1 & NULL", "Operands of & cannot be literal NULL"),
        ("SELECT 1 <> NULL", "Operands of <> cannot be literal NULL"),
        (
            "SELECT 'a' NOT LIKE NULL",
            "Operands of NOT LIKE cannot be literal NULL",
        ),
        (
            "SELECT 'a' || NULL",
            "Operands of || cannot be literal NULL",
        ),
    ] {
        let e = err(sql);
        let want = format!(
            "ERROR: {message} [at 1:{}]",
            sql.find("NULL").expect("the NULL operand") + 1
        );
        assert_eq!(e.upstream_string(), want, "{sql}");
    }
}

#[test]
fn an_unsupported_guard_and_the_literal_null_rejection_keep_upstreams_order() {
    assert_analysis_error(&[
        "SELECT CURRENT_DATE() + NULL",
        "SELECT NULL + CURRENT_DATE()",
        "SELECT CURRENT_DATE() - NULL",
        "SELECT CURRENT_TIMESTAMP() + NULL",
        "SELECT CURRENT_DATE() * NULL",
        "SELECT CURRENT_DATE() + CURRENT_DATE()",
        "SELECT CURRENT_TIMESTAMP() - CURRENT_DATE()",
        "SELECT '2020-01-01' + NULL",
        "SELECT NULL + '2020-01-01'",
        "SELECT '2020-01-01' - NULL",
        "SELECT NULL - '2020-01-01'",
    ]);

    assert_analysis_error(&[
        "SELECT STRUCT(1 AS a) = NULL",
        "SELECT NULL = STRUCT(1 AS a)",
        "SELECT STRUCT(STRUCT(1 AS b) AS a) = NULL",
        "SELECT [1] = NULL",
        "SELECT NULL = [1]",
        "SELECT STRUCT([1] AS a) = NULL",
        "SELECT STRUCT(1 AS a) < NULL",
        "SELECT [1] = [1]",
    ]);
    analyzed("SELECT STRUCT(1 AS a) = STRUCT(2 AS a)");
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

#[test]
fn unary_plus_requires_a_numeric_operand() {
    assert!(resolved("SELECT +1.5 AS n").contains("n := $query.n#1 [FLOAT64]"));
    for (sql, ty) in [
        ("SELECT +'abc'", "STRING"),
        ("SELECT +true", "BOOL"),
        ("SELECT +label FROM t", "STRING"),
    ] {
        let e = err(sql);
        let expected = format!("Operands of + must be numeric type but was {ty}");
        assert!(
            matches!(&e, Error::Analysis { message, .. } if *message == expected),
            "{sql}: {e:?}"
        );
    }
}

#[test]
fn minus_folds_into_a_literal_operand() {
    assert!(resolved("SELECT -1.5 AS n").contains("Literal(Float64(-1.5)) [FLOAT64]"));
    assert!(resolved("SELECT -0x1F AS n").contains("Literal(Int64(-31)) [INT64]"));
    assert!(
        resolved("SELECT -9223372036854775808 AS n")
            .contains("Literal(Int64(-9223372036854775808)) [INT64]")
    );
    let e = err("SELECT -9223372036854775809");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Invalid integer literal: -9223372036854775809"),
        "{e:?}"
    );
    assert!(
        resolved("SELECT -x FROM t").contains("$unary_minus(ColumnRef(t.x#1) [INT64]) [INT64]")
    );
}

#[test]
fn out_of_range_integer_literal_uses_upstreams_wording() {
    for (sql, message) in [
        (
            "SELECT 9223372036854775808",
            "Invalid integer literal: 9223372036854775808",
        ),
        (
            "SELECT 0xFFFFFFFFFFFFFFFF",
            "Invalid hex integer literal: 0xFFFFFFFFFFFFFFFF",
        ),
        (
            "SELECT -0xFFFFFFFFFFFFFFFF",
            "Invalid hex integer literal: -0xFFFFFFFFFFFFFFFF",
        ),
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message: msg, .. } if msg == message),
            "{sql}: {e:?}"
        );
    }
}
