use super::{catalog, resolved, tree};
use bigquerysql::ErrorKind;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalysisKind, Span};

fn folded(sql: &str) -> String {
    resolved(sql)
        .lines()
        .find(|l| l.contains("$col1#1 :="))
        .expect("a projected expression")
        .trim()
        .to_string()
}

#[test]
fn cast_resolves_to_a_typed_cast_and_rejects_illegal_targets() {
    assert!(!resolved("SELECT SAFE_CAST(x AS INT64) AS n FROM t").contains("Cast"));
    assert!(
        !resolved("SELECT CAST(st AS STRUCT<A INT64, B STRING>) AS s FROM nested").contains("Cast")
    );
    assert!(
        !resolved(
            "SELECT CAST(s AS STRUCT<a STRUCT<B INT64>>) AS s \
             FROM (SELECT STRUCT(STRUCT(x AS b) AS a) AS s FROM t)"
        )
        .contains("Cast")
    );
}

#[test]
fn struct_cast_decomposes_only_a_written_constructor() {
    let decomposed = [
        // SAFE_CAST passes its error mode to every field cast.
        (
            "SELECT SAFE_CAST(STRUCT(1 AS a, x AS b) AS STRUCT<c STRING, d STRING>) AS s FROM t",
            "SafeCast(ColumnRef(t.x#1) [INT64]) [STRING]",
        ),
        // A range variable has no written fields, so its struct Cast stays.
        (
            "SELECT CAST(tt AS STRUCT<c STRING, d STRING>) AS s FROM t tt",
            "Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING]) \
             [STRUCT<x INT64, label STRING>]) [STRUCT<c STRING, d STRING>]",
        ),
        (
            "SELECT CAST((tt) AS STRUCT<c STRING, d STRING>) AS s FROM t tt",
            "Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING]) \
             [STRUCT<x INT64, label STRING>]) [STRUCT<c STRING, d STRING>]",
        ),
        // The exception applies per field: the outer constructor still decomposes.
        (
            "SELECT CAST(STRUCT(tt AS a) AS STRUCT<c STRUCT<p STRING, q STRING>>) AS s FROM t tt",
            "MakeStruct(Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING]) \
             [STRUCT<x INT64, label STRING>]) [STRUCT<p STRING, q STRING>])",
        ),
        // A failing first field leaves every field unconverted.
        (
            "SELECT CAST(('abc', x) AS STRUCT<c DATE, d STRING>) AS s FROM t",
            "Cast(MakeStruct(Literal(String(\"abc\")) [STRING], ColumnRef(t.x#1) [INT64]) \
             [STRUCT<STRING, INT64>]) [STRUCT<c DATE, d STRING>]",
        ),
        // Upstream and BigQuery fail internally here; fornwall/smallquery#197 tracks this answer.
        (
            "SELECT CAST(CAST(tt AS STRUCT<x INT64, label STRING>) AS STRUCT<c STRING, \
             d STRING>) AS s FROM t tt",
            "Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING])",
        ),
    ];
    for (sql, cast) in decomposed {
        let dump = resolved(sql);
        assert!(dump.contains(cast), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn types_without_a_bigquery_spelling_are_not_found() {
    // BigQuery has MEASURE but gives it no written spelling.
    for (sql, span, reply) in [
        (
            "SELECT CAST(NULL AS TOKENLIST)",
            Some(Span::new(20, 29)),
            "ERROR: Type not found: TOKENLIST [at 1:21]",
        ),
        (
            "SELECT CAST(NULL AS COLUMN_LIST_SPEC)",
            Some(Span::new(20, 36)),
            "ERROR: Type not found: COLUMN_LIST_SPEC [at 1:21]",
        ),
        (
            "SELECT CAST(NULL AS MEASURE)",
            None,
            "ERROR: Type not found: MEASURE [at 1:21]",
        ),
        (
            "SELECT CAST(NULL AS `MEASURE`)",
            None,
            "ERROR: Type not found: MEASURE [at 1:21]",
        ),
        (
            "CREATE TABLE t (x INT64, m MEASURE)",
            None,
            "ERROR: Type not found: MEASURE [at 1:28]",
        ),
    ] {
        let error = tree(&catalog(), sql).unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::TypeNotFound),
            "for `{sql}`"
        );
        assert_eq!(error.upstream_string(), reply, "for `{sql}`");
        if let Some(span) = span {
            assert_eq!(error.span(), Some(span), "for `{sql}`");
        }
    }
}

#[test]
fn bignumeric_to_numeric_rounds_half_away_from_zero() {
    for (image, want) in [
        ("1.23456789012345", "1.23456789"),
        ("1.0000000005", "1.000000001"),
        ("-1.0000000005", "-1.000000001"),
        ("1.0000000004", "1"),
        ("2.0000000005", "2.000000001"),
        ("-0.0000000005", "-0.000000001"),
        ("0", "0"),
        (
            "99999999999999999999999999999.9999999994",
            "99999999999999999999999999999.999999999",
        ),
    ] {
        assert_eq!(
            folded(&format!("SELECT CAST(BIGNUMERIC '{image}' AS NUMERIC)")),
            format!("$col1#1 := Literal(Decimal(\"{want}\"), has_explicit_type) [NUMERIC]"),
            "BIGNUMERIC '{image}' AS NUMERIC"
        );
    }
    for image in ["1e30", "99999999999999999999999999999.9999999995"] {
        let line = folded(&format!("SELECT CAST(BIGNUMERIC '{image}' AS NUMERIC)"));
        assert!(
            line.starts_with("$col1#1 := Cast(Literal(Decimal(") && line.ends_with("[NUMERIC]"),
            "BIGNUMERIC '{image}' AS NUMERIC: {line}"
        );
    }
    assert_eq!(
        folded("SELECT CAST(NUMERIC '1.5' AS BIGNUMERIC)"),
        "$col1#1 := Literal(Decimal(\"1.5\"), has_explicit_type) [BIGNUMERIC]",
    );
}

#[test]
fn casting_a_double_to_string_is_its_round_trip_image() {
    assert_eq!(
        folded("SELECT CAST(CAST(1e15 AS STRING) AS INT64)"),
        "$col1#1 := Cast(Literal(String(\"1e+15\"), has_explicit_type) [STRING]) [INT64]"
    );
    assert_eq!(
        folded("SELECT CAST(CAST(1e2 AS STRING) AS INT64)"),
        "$col1#1 := Literal(Int64(100), has_explicit_type) [INT64]"
    );
}

#[test]
fn a_double_literal_cast_to_a_decimal_reparses_its_image() {
    let parenthesized = resolved("SELECT CAST((2.0) AS NUMERIC), CAST((-2.0) AS NUMERIC)");
    assert_eq!(
        parenthesized
            .matches("Literal(Decimal(\"2\"), has_explicit_type) [NUMERIC]")
            .count(),
        1,
        "in:\n{parenthesized}"
    );
    assert_eq!(
        parenthesized
            .matches("Literal(Decimal(\"-2\"), has_explicit_type) [NUMERIC]")
            .count(),
        1,
        "in:\n{parenthesized}"
    );
    assert_eq!(
        folded("SELECT CAST(-(2.0) AS NUMERIC)"),
        "$col1#1 := Cast($unary_minus(Literal(Float64(2.0)) [FLOAT64]) [FLOAT64]) [NUMERIC]"
    );
    let plus = resolved(
        "SELECT CAST(+2.0 AS NUMERIC), CAST(+ +2.0 AS NUMERIC), CAST(+(2.0) AS NUMERIC), \
         CAST(+(-2.0) AS NUMERIC)",
    );
    assert_eq!(
        plus.matches("Literal(Decimal(\"2\"), has_explicit_type) [NUMERIC]")
            .count(),
        3,
        "in:\n{plus}"
    );
    assert_eq!(
        plus.matches("Literal(Decimal(\"-2\"), has_explicit_type) [NUMERIC]")
            .count(),
        1,
        "in:\n{plus}"
    );
    assert_eq!(
        folded("SELECT CAST(- +2.0 AS NUMERIC)"),
        "$col1#1 := Cast($unary_minus(Literal(Float64(2.0)) [FLOAT64]) [FLOAT64]) [NUMERIC]"
    );
    for (spelling, from_image, from_value) in [
        (
            "12345678901234567890.123456789 AS NUMERIC",
            "Decimal(\"12345678901234567890.123456789\"), has_explicit_type) [NUMERIC]",
            "Decimal(\"12345678901234567168\"), has_explicit_type) [NUMERIC]",
        ),
        (
            "0.1 AS BIGNUMERIC",
            "Decimal(\"0.1\"), has_explicit_type) [BIGNUMERIC]",
            "Decimal(\"0.10000000000000000555111512312578270212\"), has_explicit_type) \
             [BIGNUMERIC]",
        ),
        (
            "5e-39 AS BIGNUMERIC",
            "Decimal(\"0.00000000000000000000000000000000000001\"), has_explicit_type) \
             [BIGNUMERIC]",
            "Decimal(\"0\"), has_explicit_type) [BIGNUMERIC]",
        ),
        (
            "9223372036854775807.0 AS NUMERIC",
            "Decimal(\"9223372036854775807\"), has_explicit_type) [NUMERIC]",
            "Decimal(\"9223372036854775808\"), has_explicit_type) [NUMERIC]",
        ),
    ] {
        assert_eq!(
            folded(&format!("SELECT CAST({spelling})")),
            format!("$col1#1 := Literal({from_image}"),
            "for `{spelling}`"
        );
        let inner = spelling.replace(" AS ", " AS FLOAT64) AS ");
        assert_eq!(
            folded(&format!("SELECT CAST(CAST({inner})")),
            format!("$col1#1 := Literal({from_value}"),
            "for the FLOAT64 `{spelling}`"
        );
    }
    assert_eq!(
        folded("SELECT CAST(CAST(1e29 AS FLOAT64) AS NUMERIC)"),
        "$col1#1 := Literal(Decimal(\"99999999999999991433150857216\"), has_explicit_type) \
         [NUMERIC]"
    );
    assert_eq!(
        folded("SELECT SAFE_CAST(CAST(1.0000000000000001e29 AS FLOAT64) AS NUMERIC)"),
        "$col1#1 := Literal(Null, has_explicit_type) [NUMERIC]"
    );
    assert_eq!(
        folded("SELECT SAFE_CAST(CAST(5.78960446186581e38 AS FLOAT64) AS BIGNUMERIC)"),
        "$col1#1 := Literal(Null, has_explicit_type) [BIGNUMERIC]"
    );
    assert_eq!(
        resolved(
            "SELECT cast(cast('99999999999999999999999999999.999999999' AS FLOAT64) AS NUMERIC), \
             cast(cast('-99999999999999999999999999999.999999999' AS FLOAT64) AS NUMERIC)"
        )
        .lines()
        .filter(|l| l.contains("#1 :=") || l.contains("#2 :="))
        .map(str::trim)
        .collect::<Vec<_>>(),
        [
            "$col1#1 := Literal(Decimal(\"99999999999999991433150857216\"), has_explicit_type) \
             [NUMERIC]",
            "$col2#2 := Literal(Decimal(\"-99999999999999991433150857216\"), has_explicit_type) \
             [NUMERIC]",
        ]
    );
    assert_eq!(
        resolved(
            "SELECT cast(cast('578960446186580977117854925043439539266\
             .34992332820282019728792003956564819967' AS FLOAT64) AS BIGNUMERIC), \
             cast(cast('-578960446186580977117854925043439539266\
             .34992332820282019728792003956564819968' AS FLOAT64) AS BIGNUMERIC)"
        )
        .lines()
        .filter(|l| l.contains("#1 :=") || l.contains("#2 :="))
        .map(str::trim)
        .collect::<Vec<_>>(),
        [
            "$col1#1 := Literal(Decimal(\"578960446186580955070694765308237840384\"), \
             has_explicit_type) [BIGNUMERIC]",
            "$col2#2 := Literal(Decimal(\"-578960446186580955070694765308237840384\"), \
             has_explicit_type) [BIGNUMERIC]",
        ]
    );
    assert_eq!(
        folded("SELECT CAST(CAST('inf' AS FLOAT64) AS NUMERIC)"),
        "$col1#1 := Cast(Literal(Float64(inf), has_explicit_type) [FLOAT64]) [NUMERIC]"
    );
    assert_eq!(
        folded("SELECT SAFE_CAST(CAST('nan' AS FLOAT64) AS NUMERIC)"),
        "$col1#1 := Literal(Null, has_explicit_type) [NUMERIC]"
    );
}

#[test]
fn casting_a_decimal_to_int64_rounds_half_away_from_zero() {
    for (image, want) in [
        ("1.5", 2),
        ("2.5", 3),
        ("-1.5", -2),
        ("-2.5", -3),
        ("0.5", 1),
        ("-0.5", -1),
        ("0.4", 0),
        ("-0.4", 0),
        ("9.999999999", 10),
        ("9223372036854775807.4", i64::MAX),
        ("-9223372036854775808.4", i64::MIN),
    ] {
        for spelling in ["NUMERIC", "BIGNUMERIC"] {
            assert_eq!(
                folded(&format!("SELECT CAST({spelling} '{image}' AS INT64)")),
                format!("$col1#1 := Literal(Int64({want}), has_explicit_type) [INT64]"),
                "{spelling} '{image}' AS INT64"
            );
        }
    }
    for (spelling, image) in [
        ("NUMERIC", "99999999999999999999999999999.999999999"),
        ("NUMERIC", "9223372036854775807.5"),
        ("NUMERIC", "-9223372036854775808.5"),
        (
            "BIGNUMERIC",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819967",
        ),
        ("BIGNUMERIC", "9223372036854775807.5"),
    ] {
        let line = folded(&format!("SELECT CAST({spelling} '{image}' AS INT64)"));
        assert!(
            line.starts_with("$col1#1 := Cast(Literal(Decimal(") && line.ends_with("[INT64]"),
            "{spelling} '{image}' AS INT64: {line}"
        );
    }
}
