use super::{
    assert_analysis_error, assert_resolves, assert_service_replies,
    assert_service_replies_with_evidence, assert_upstream_replies, err, resolved,
};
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
    assert_eq!(
        resolved("SELECT CAST(1 AS FLOAT64) AS f").trim_end(),
        "\
QueryStmt
  output_columns:
    f := $query.f#1 [FLOAT64]
  ProjectScan [$query.f#1]
    f#1 := Literal(Float64(1.0), has_explicit_type) [FLOAT64]
    SingleRowScan",
    );
    assert!(
        resolved("SELECT CAST(1 AS INT64) AS n")
            .contains("n#1 := Literal(Int64(1), has_explicit_type) [INT64]")
    );
    assert!(
        resolved(r#"SELECT CAST("abc" AS INT64) AS n"#)
            .contains("n#1 := Cast(Literal(String(\"abc\")) [STRING]) [INT64]")
    );
    assert!(
        resolved(r#"SELECT CAST("\t0x10" AS INT64) AS n"#)
            .contains("n#1 := Cast(Literal(String(\"\\t0x10\")) [STRING]) [INT64]")
    );
    assert!(
        resolved(r#"SELECT CAST("- 0x10" AS INT64) AS n"#)
            .contains("n#1 := Cast(Literal(String(\"- 0x10\")) [STRING]) [INT64]")
    );
    assert!(
        resolved(r#"SELECT CAST("0x10 " AS INT64) AS n"#)
            .contains("n#1 := Literal(Int64(16), has_explicit_type) [INT64]")
    );
    assert!(
        resolved(r#"SELECT CAST("12 " AS INT64) AS n"#)
            .contains("n#1 := Literal(Int64(12), has_explicit_type) [INT64]")
    );
    assert!(
        resolved(r#"SELECT SAFE_CAST("abc" AS INT64) AS n"#)
            .contains("n#1 := Literal(Null, has_explicit_type) [INT64]")
    );
    assert!(
        resolved(r#"SELECT SAFE_CAST("1" AS INT64) AS n"#)
            .contains("n#1 := Literal(Int64(1), has_explicit_type) [INT64]")
    );
    assert!(
        resolved("SELECT SAFE_CAST(label AS INT64) AS n FROM t")
            .contains("SafeCast(ColumnRef(t.label#2) [STRING]) [INT64]")
    );
    assert_eq!(
        resolved("SELECT CAST(x AS INT64) AS n FROM t").trim_end(),
        "\
QueryStmt
  output_columns:
    n := t.x#1 [INT64]
  ProjectScan [t.x#1]
    TableScan(t) [t.x#1] column_index_list=[0]",
    );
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
    assert!(resolved("SELECT CAST(x AS STRING) AS n FROM t").contains("Cast(ColumnRef(t.x#1)"));
    assert_analysis_error(&["SELECT CAST(x AS DATE) FROM t"]);
    assert_analysis_error(&["SELECT CAST(x AS int32) FROM t"]);
    assert_eq!(
        err("SELECT CAST(x AS STRING(10)) FROM t").bigquery_string(),
        "Parameterized types are not allowed in CAST expressions."
    );
    assert_eq!(
        err("SELECT CAST(label AS STRING COLLATE 'und:ci') FROM t").upstream_string(),
        "ERROR: Type with collation name is not supported in cast [at 1:29]"
    );
    assert_eq!(
        err("SELECT CAST(nosuchname AS STRING COLLATE 'und:ci')").upstream_string(),
        "ERROR: Type with collation name is not supported in cast [at 1:34]"
    );
    assert_analysis_error(&[
        "SELECT CAST(x AS ARRAY<INT64>) FROM t",
        "SELECT CAST(x AS STRUCT<a INT64>) FROM t",
    ]);
    assert!(resolved("SELECT CAST(x AS BOOL) AS b FROM t").contains("Cast(ColumnRef(t.x#1)"));
    assert!(
        resolved("SELECT CAST(label AS BYTES) AS y FROM t").contains("Cast(ColumnRef(t.label#2)")
    );
    assert_eq!(
        err("SELECT CAST(1.0 AS BOOL)").upstream_string(),
        "ERROR: Invalid cast from FLOAT64 to BOOL [at 1:13]"
    );
}

#[test]
fn a_cast_over_a_written_struct_constructor_casts_the_fields_and_over_anything_else_does_not() {
    for written in [
        "STRUCT(1 AS a, x AS b)",
        "(1, x)",
        "((1, x))",
        "STRUCT<a INT64, b INT64>(1, x)",
        "CAST((1, x) AS STRUCT<a INT64, b INT64>)",
    ] {
        let sql = format!("SELECT CAST({written} AS STRUCT<c STRING, d STRING>) AS s FROM t");
        assert!(
            resolved(&sql).contains(
                "MakeStruct(Literal(String(\"1\"), has_explicit_type) [STRING], \
                 Cast(ColumnRef(t.x#1) [INT64]) [STRING]) [STRUCT<c STRING, d STRING>]"
            ),
            "`{sql}`: a struct constructor is reached through parentheses and through a \
             gratuitous CAST, so all five written forms decompose",
        );
    }
    assert!(
        resolved(
            "SELECT SAFE_CAST(STRUCT(1 AS a, x AS b) AS STRUCT<c STRING, d STRING>) AS s \
                  FROM t"
        )
        .contains("SafeCast(ColumnRef(t.x#1) [INT64]) [STRING]"),
        "`return_null_on_error` is passed down to every field cast unchanged",
    );

    for written in ["tt", "(tt)"] {
        let sql = format!("SELECT CAST({written} AS STRUCT<c STRING, d STRING>) AS s FROM t tt");
        assert!(
            resolved(&sql).contains(
                "Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING]) \
                 [STRUCT<x INT64, label STRING>]) [STRUCT<c STRING, d STRING>]"
            ),
            "`{sql}`: a range variable resolves to a MakeStruct with no written field \
             expressions behind it, so the struct Cast is kept rather than decomposed",
        );
    }
    assert!(
        resolved(
            "SELECT CAST(STRUCT(tt AS a) AS STRUCT<c STRUCT<p STRING, q STRING>>) AS s FROM t tt"
        )
        .contains(
            "MakeStruct(Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING]) \
             [STRUCT<x INT64, label STRING>]) [STRUCT<p STRING, q STRING>])"
        ),
        "the written field expression travels with the field, so the exception applies per \
         field: the outer constructor decomposes and the inner path expression does not",
    );

    assert!(
        resolved("SELECT CAST(('abc', x) AS STRUCT<c DATE, d STRING>) AS s FROM t").contains(
            "Cast(MakeStruct(Literal(String(\"abc\")) [STRING], ColumnRef(t.x#1) [INT64]) \
             [STRUCT<STRING, INT64>]) [STRUCT<c DATE, d STRING>]"
        ),
        "the field that fails is the first one, so nothing is converted at all — including the \
         INT64 column after it, which is left un-cast rather than cast to STRING",
    );

    assert!(
        resolved(
            "SELECT CAST(CAST(tt AS STRUCT<x INT64, label STRING>) AS STRUCT<c STRING, \
                  d STRING>) AS s FROM t tt"
        )
        .contains("Cast(MakeStruct(ColumnRef(t.x#1) [INT64], ColumnRef(t.label#2) [STRING])"),
        "upstream answers this one `GOOGLESQL_RET_CHECK failure (function_resolver.cc) \
         Cannot obtain the AST expressions for field arguments of struct constructor`, and so \
         does the live service — `An internal error occurred ... Error: 80038528`, measured \
         2026-08-05 through `scripts/bq_oracle.py` on `SELECT CAST(CAST(t AS STRUCT<a INT64, \
         b STRING>) AS STRUCT<c STRING, d STRING>) FROM (SELECT 1 AS a, 'x' AS b) t`. This \
         port decides on what it finds after skipping the inner cast and answers with the \
         struct Cast. Tracked as fornwall/smallquery#197",
    );
}

#[test]
fn a_type_whose_feature_is_off_is_type_not_found_rather_than_unsupported() {
    for (sql, span, reply) in [
        (
            "SELECT CAST(NULL AS TOKENLIST)",
            Span::new(20, 29),
            "ERROR: Type not found: TOKENLIST [at 1:21]",
        ),
        (
            "SELECT CAST(NULL AS COLUMN_LIST_SPEC)",
            Span::new(20, 36),
            "ERROR: Type not found: COLUMN_LIST_SPEC [at 1:21]",
        ),
    ] {
        let error = err(sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::TypeNotFound),
            "{sql}"
        );
        assert_eq!(error.span(), Some(span), "{sql}");
        assert_eq!(error.upstream_string(), reply, "{sql}");
    }
}

#[test]
fn measure_is_type_not_found_because_bigquery_gives_the_type_no_written_name() {
    const WHY: &str = "BigQuery has the MEASURE type but gives it no written spelling \
                       whatsoever, so every position where a type name is legal must keep \
                       answering `Type not found`. Measured on bigquerytest-503519 2026-08-10, \
                       one dry run each: `SELECT CAST(NULL AS MEASURE)` and `SELECT CAST(NULL \
                       AS `MEASURE`)` at [1:21], `CREATE TABLE sq_scratch.p (x INT64, m \
                       MEASURE)` at [1:39], `ALTER TABLE sq_scratch.sweep ADD COLUMN m MEASURE` \
                       at [1:43] and `CREATE FUNCTION sq_scratch.f() RETURNS MEASURE AS (1)` at \
                       [1:40]. Casting a graph measure column answers `Invalid cast from \
                       MEASURE<INT64> to INT64`.";
    for sql in [
        "SELECT CAST(NULL AS MEASURE)",
        "SELECT CAST(NULL AS `MEASURE`)",
    ] {
        let error = err(sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::TypeNotFound),
            "for `{sql}`\n  {WHY}",
        );
        assert_eq!(
            error.upstream_string(),
            "ERROR: Type not found: MEASURE [at 1:21]",
            "for `{sql}`\n  {WHY}",
        );
    }
    assert_eq!(
        err("CREATE TABLE t (x INT64, m MEASURE)").upstream_string(),
        "ERROR: Type not found: MEASURE [at 1:28]",
        "a column position answers it too; the shorter table name here is why the offset is not \
         the service's [1:39]\n  {WHY}",
    );
}

#[test]
fn catalog_type_lookup_distinguishes_misses_from_proto_and_enum_types() {
    assert_analysis_error(&[
        "SELECT CAST(NULL AS INT8)",
        "SELECT CAST(NULL AS VARCHAR)",
        "SELECT CAST(NULL AS CHAR)",
        "SELECT CAST(NULL AS NOSUCHTYPE)",
        "CREATE TABLE u (a NOSUCHTYPE)",
        "SELECT STRUCT<a NOSUCHTYPE>(1)",
    ]);
    let enum_dump = resolved("SELECT CAST(NULL AS TestEnum)");
    assert!(
        enum_dump.contains("Literal(Null, has_explicit_type) [`googlesql_test.TestEnum`]"),
        "{enum_dump}"
    );
    let proto_dump = resolved("SELECT CAST(NULL AS `googlesql_test.KitchenSinkPB`)");
    assert!(
        proto_dump.contains("Literal(Null, has_explicit_type) [`googlesql_test.KitchenSinkPB`]"),
        "{proto_dump}"
    );
}

#[test]
fn a_struct_to_struct_cast_is_decided_field_by_field() {
    assert_resolves(&[
        "SELECT CAST(STRUCT(-0.0 AS a) AS STRUCT<b STRING>)",
        "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b STRING>)",
        "SELECT CAST(STRUCT('a' AS a) AS STRUCT<b BYTES>)",
        "SELECT CAST(STRUCT(b'x' AS a) AS STRUCT<b STRING>)",
        "SELECT CAST(STRUCT('2020-01-01' AS a) AS STRUCT<b DATE>)",
        "SELECT CAST(STRUCT('2020-01-01' AS a) AS STRUCT<b TIMESTAMP>)",
        "SELECT CAST(STRUCT(DATE '2020-01-01' AS a) AS STRUCT<b TIMESTAMP>)",
        "SELECT CAST(STRUCT(TRUE AS a) AS STRUCT<b INT64>)",
        "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b BOOL>)",
        "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b NUMERIC>)",
        "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b FLOAT64>)",
        "SELECT CAST(STRUCT('x' AS a) AS STRUCT<b INT64>)",
        "SELECT CAST(STRUCT([1] AS a) AS STRUCT<b ARRAY<INT64>>)",
        "SELECT CAST(STRUCT(STRUCT(1 AS x) AS a) AS STRUCT<b STRUCT<y STRING>>)",
        "SELECT CAST(STRUCT(STRUCT(1 AS x) AS a) AS STRUCT<b STRUCT<y INT64>>)",
        "SELECT CAST(STRUCT(1 AS a, 'x' AS b) AS STRUCT<c STRING, d INT64>)",
        "SELECT CAST(STRUCT(1 AS a, 'x' AS b) AS STRUCT<c STRING, d DATE>)",
        "SELECT CAST(STRUCT(JSON '1' AS a) AS STRUCT<b JSON>)",
        "SELECT CAST(x AS STRUCT<b STRING>) FROM UNNEST([STRUCT(-0.0 AS a)]) AS x",
        "SELECT CAST(x AS STRUCT<STRING>) FROM UNNEST([STRUCT(-0.0 AS a)]) AS x",
        "SELECT CAST(x AS STRUCT<DATE>) FROM UNNEST([STRUCT('2020-01-01' AS a)]) AS x",
    ]);
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b BYTES>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b BYTES> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b DATE>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b DATE> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b TIMESTAMP>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b TIMESTAMP> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b GEOGRAPHY>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b GEOGRAPHY> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b INTERVAL>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b INTERVAL> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b ARRAY<INT64>>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b ARRAY<INT64>> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b STRUCT<c INT64>>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b STRUCT<c INT64>> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a, 2 AS b) AS STRUCT<c STRING>)",
                "Invalid cast from STRUCT<a INT64, b INT64> to STRUCT<c STRING> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT([1] AS a) AS STRUCT<b ARRAY<STRING>>)",
                "Invalid cast from STRUCT<a ARRAY<INT64>> to STRUCT<b ARRAY<STRING>> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(STRUCT(1 AS x) AS a) AS STRUCT<b STRUCT<y DATE>>)",
                "Invalid cast from STRUCT<a STRUCT<x INT64>> to STRUCT<b STRUCT<y DATE>> at [1:13]",
            ),
            (
                "SELECT CAST(x AS STRUCT<b BYTES>) FROM UNNEST([STRUCT(1 AS a)]) AS x",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b BYTES> at [1:13]",
            ),
            (
                "SELECT CAST(x AS STRUCT<b ARRAY<STRING>>) FROM UNNEST([STRUCT([1] AS a)]) AS x",
                "Invalid cast from STRUCT<a ARRAY<INT64>> to STRUCT<b ARRAY<STRING>> at [1:13]",
            ),
        ],
        "the rule is field-wise: a field pair that is already equal is skipped, and one \
         that is not must be explicitly castable. Every row is the live service's reply to \
         that exact statement (dry run 2026-08-01)",
    );
}

#[test]
fn an_untyped_null_in_a_struct_constructor_takes_the_cast_targets_field_type() {
    assert_resolves(&[
        "SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b GEOGRAPHY>)",
        "SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b ARRAY<INT64>>)",
        "SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b STRUCT<c INT64>>)",
        "SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b INTERVAL>)",
        "SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b STRING>)",
        "SELECT CAST(STRUCT(NULL) AS STRUCT<b STRING>)",
        "SELECT CAST(STRUCT(STRUCT(NULL AS x) AS a) AS STRUCT<b STRUCT<y GEOGRAPHY>>)",
        "SELECT CAST(STRUCT(NULL AS a, x AS b) AS STRUCT<c GEOGRAPHY, d INT64>) \
         FROM UNNEST([1]) x",
    ]);
    assert_eq!(
        resolved("SELECT CAST(STRUCT(NULL AS a) AS STRUCT<b GEOGRAPHY>)"),
        "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#1 [STRUCT<b GEOGRAPHY>]
  ProjectScan [$query.$col1#1]
    $col1#1 := Literal(Struct([Null]), has_explicit_type) [STRUCT<b GEOGRAPHY>]
    SingleRowScan
",
        "the NULL is typed from the target field and the cast collapses"
    );
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT CAST(STRUCT(CAST(NULL AS INT64) AS a) AS STRUCT<b GEOGRAPHY>)",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b GEOGRAPHY> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(NULL AS a, 1 AS b) AS STRUCT<c GEOGRAPHY, d BYTES>)",
                "Invalid cast from STRUCT<a INT64, b INT64> to STRUCT<c GEOGRAPHY, d BYTES> at [1:13]",
            ),
            (
                "SELECT CAST(x AS STRUCT<b GEOGRAPHY>) FROM UNNEST([STRUCT(NULL AS a)]) AS x",
                "Invalid cast from STRUCT<a INT64> to STRUCT<b GEOGRAPHY> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT([] AS a) AS STRUCT<b ARRAY<GEOGRAPHY>>)",
                "Invalid cast from STRUCT<a ARRAY<INT64>> to STRUCT<b ARRAY<GEOGRAPHY>> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(CAST(NULL AS INT64) AS a, x AS b) \
                 AS STRUCT<c GEOGRAPHY, d INT64>) FROM UNNEST([1]) x",
                "Invalid cast from STRUCT<a INT64, b INT64> to STRUCT<c GEOGRAPHY, d INT64> at [1:13]",
            ),
            (
                "SELECT CAST(STRUCT(1 AS a, x AS b) AS STRUCT<c GEOGRAPHY, d INT64>) \
                 FROM UNNEST([1]) x",
                "Invalid cast from STRUCT<a INT64, b INT64> to STRUCT<c GEOGRAPHY, d INT64> at [1:13]",
            ),
        ],
        "the shaping reaches an *untyped* NULL and nothing else: an explicit CAST(NULL AS \
         INT64) keeps its type, a struct that has already become a column is past being \
         shaped, and `[]` is not shaped at all. Every row is the service's reply to that \
         statement (dry run 2026-08-01)",
    );
}

#[test]
fn a_json_struct_field_inherits_the_scalar_json_cast_gap() {
    assert_eq!(
        err("SELECT CAST(1 AS JSON)").bigquery_string(),
        "Invalid cast from INT64 to JSON at [1:13]",
        "the live service accepts `SELECT CAST(1 AS JSON)`; `cast_allowed` has no JSON arm at \
         all, which is a scalar gap this crate has independently of any struct"
    );
    assert_eq!(
        err("SELECT CAST(STRUCT(1 AS a) AS STRUCT<b JSON>)").bigquery_string(),
        "Invalid cast from STRUCT<a INT64> to STRUCT<b JSON> at [1:13]",
        "the service accepts this one too (dry run 2026-08-01); the field-wise rule asks \
         `cast_allowed` per field, so closing the scalar gap closes this row with it"
    );
}

#[test]
fn a_constant_struct_cast_folds_one_field_at_a_time() {
    for (sql, folded, answered) in [
        (
            "SELECT CAST(STRUCT(1 AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("1")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("1")"#,
        ),
        (
            "SELECT CAST(STRUCT(-0.0 AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("0")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("0")"#,
        ),
        (
            "SELECT CAST(STRUCT(STRUCT(-0.0 AS x) AS a) AS STRUCT<b STRUCT<y STRING>>) AS s",
            r#"s#1 := Literal(Struct([Struct([String("0")])]), has_explicit_type) [STRUCT<b STRUCT<y STRING>>]"#,
            r#"STRUCT(STRUCT("0"))"#,
        ),
        (
            "SELECT CAST(STRUCT(-0.0 AS a, [STRUCT(1 AS x)] AS c) \
             AS STRUCT<b STRING, d ARRAY<STRUCT<y INT64>>>) AS s",
            r#"s#1 := Literal(Struct([String("0"), Array([Struct([Int64(1)])])]), has_explicit_type) [STRUCT<b STRING, d ARRAY<STRUCT<y INT64>>>]"#,
            r#"STRUCT("0", [STRUCT(1)])"#,
        ),
        (
            "SELECT CAST(STRUCT(CAST('nan' AS FLOAT64) AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("nan")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("nan")"#,
        ),
        (
            "SELECT CAST(STRUCT(1.5 AS a) AS STRUCT<b INT64>) AS s",
            "s#1 := Literal(Struct([Int64(2)]), has_explicit_type) [STRUCT<b INT64>]",
            "STRUCT(2)",
        ),
        (
            "SELECT CAST(STRUCT(1e20 AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("1e+20")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("1e+20")"#,
        ),
        (
            "SELECT CAST(STRUCT(9007199254740993.0 AS a) AS STRUCT<b NUMERIC>) AS s",
            r#"s#1 := Literal(Struct([Decimal("9007199254740992")]), has_explicit_type) [STRUCT<b NUMERIC>]"#,
            "STRUCT(9007199254740992)",
        ),
        (
            "SELECT CAST(STRUCT(TIMESTAMP '2020-01-01 00:00:00+00' AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("2020-01-01 00:00:00+00")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("2020-01-01 00:00:00+00")"#,
        ),
        (
            "SELECT CAST(STRUCT(NUMERIC '1.10' AS a) AS STRUCT<b STRING>) AS s",
            r#"s#1 := Literal(Struct([String("1.1")]), has_explicit_type) [STRUCT<b STRING>]"#,
            r#"STRUCT("1.1")"#,
        ),
    ] {
        assert!(
            resolved(sql).contains(folded),
            "`{sql}` must fold to `{folded}`. The live service answers `{answered}` (real \
             query, 2026-08-04), which is the folded answer and not the executed one: the fold \
             canonicalizes a signed zero where execution keeps its sign, so the column-valued \
             twin of the second row answers `STRUCT(\"-0\")` on the same service. The NUMERIC \
             row rules out the float literal's written image — a struct field is reached \
             through `CastValue`, so 9007199254740993.0 folds as the double it rounded \
             to.\n{}",
            resolved(sql),
        );
    }
}

#[test]
fn a_struct_field_whose_fold_fails_nulls_that_field_only_under_safe_cast() {
    for (sql, folded, answered) in [
        (
            "SELECT SAFE_CAST(STRUCT('x' AS a) AS STRUCT<b INT64>) AS s",
            "s#1 := Literal(Struct([Null]), has_explicit_type) [STRUCT<b INT64>]",
            "STRUCT(NULL)",
        ),
        (
            "SELECT SAFE_CAST(STRUCT(-0.0 AS a, 'x' AS c) AS STRUCT<b STRING, d INT64>) AS s",
            r#"s#1 := Literal(Struct([String("0"), Null]), has_explicit_type) [STRUCT<b STRING, d INT64>]"#,
            r#"STRUCT("0", NULL)"#,
        ),
    ] {
        assert!(
            resolved(sql).contains(folded),
            "`{sql}` must fold to `{folded}`. The live service answers `{answered}` (real \
             query, 2026-08-04) — a STRUCT holding a NULL field, not a NULL STRUCT, which the \
             same query separated by asking `CAST(NULL AS STRUCT<b INT64>)` beside it and \
             getting a bare `null` where these answer `{{\"f\": [{{\"v\": null}}]}}`.\n{}",
            resolved(sql),
        );
    }
    assert!(
        resolved("SELECT CAST(STRUCT('x' AS a) AS STRUCT<b INT64>) AS s").contains(
            r#"s#1 := Cast(Literal(Struct([String("x")])) [STRUCT<a STRING>]) [STRUCT<b INT64>]"#
        ),
        "without SAFE the same failing field leaves the cast standing, to be answered at \
         execution: the live service accepts this statement on a dry run and answers \
         `Bad int64 value: x` when it is run (2026-08-04)",
    );
    assert!(
        resolved("SELECT CAST(x AS STRUCT<b STRING>) AS s FROM UNNEST([STRUCT(-0.0 AS a)]) AS x")
            .contains("s#2 := Cast(ColumnRef($array.x#1) [STRUCT<a FLOAT64>]) [STRUCT<b STRING>]"),
        "a struct-valued *column* reaches no fold at all, which is why the emulator's \
         `-0` for this shape is right where the folded spelling's `-0` was wrong: the live \
         service answers `STRUCT(\"-0\")` here and `STRUCT(\"0\")` for the constant \
         (one real query, 2026-08-04)",
    );
}

#[test]
fn cast_to_a_composite_target_resolves_or_rejects_as_the_service_does() {
    assert_eq!(
        err("SELECT CAST(nosuchname AS ARRAY<ARRAY<INT64>>)").upstream_string(),
        "ERROR: Arrays of arrays are not supported [at 1:27]"
    );
    assert_eq!(
        err("SELECT CAST(nosuchname AS STRING(10))").upstream_string(),
        "ERROR: Unrecognized name: nosuchname [at 1:13]"
    );
    assert_eq!(
        err("SELECT CAST(1 AS ARRAY<ARRAY<INT64>>)").upstream_string(),
        "ERROR: Arrays of arrays are not supported [at 1:18]"
    );

    assert!(
        resolved("SELECT CAST([1] AS ARRAY<INT64>) AS a")
            .contains("a#1 := Literal(Array([Int64(1)]), has_explicit_type) [ARRAY<INT64>]")
    );
    assert!(
        resolved("SELECT CAST([STRUCT(1)] AS ARRAY<STRUCT<x INT64>>) AS a").contains(
            "a#1 := Literal(Array([Struct([Int64(1)])]), has_explicit_type) [ARRAY<STRUCT<x INT64>>]"
        )
    );
    assert!(
        resolved("SELECT CAST([] AS ARRAY<STRING>) AS a")
            .contains("a#1 := Literal(Array([]), has_explicit_type) [ARRAY<STRING>]")
    );
    assert!(
        resolved("SELECT CAST(NULL AS ARRAY<INT64>) AS a")
            .contains("a#1 := Literal(Null, has_explicit_type) [ARRAY<INT64>]")
    );

    assert_eq!(
        err("SELECT CAST([1] AS ARRAY<FLOAT64>)").upstream_string(),
        "ERROR: Casting between arrays with incompatible element types is not supported: Invalid \
         cast from ARRAY<INT64> to ARRAY<FLOAT64> [at 1:13]"
    );
    for (sql, message) in [
        (
            "SELECT CAST(1 AS ARRAY<INT64>)",
            "Invalid cast from INT64 to ARRAY<INT64>",
        ),
        (
            "SELECT CAST(1 AS STRUCT<a INT64>)",
            "Invalid cast from INT64 to STRUCT<a INT64>",
        ),
        (
            "SELECT CAST([1] AS STRUCT<a INT64>)",
            "Invalid cast from ARRAY<INT64> to STRUCT<a INT64>",
        ),
        (
            "SELECT CAST(STRUCT(1) AS STRING)",
            "Invalid cast from STRUCT<INT64> to STRING",
        ),
        (
            "SELECT CAST(STRUCT(1) AS STRUCT<a INT64, b INT64>)",
            "Invalid cast from STRUCT<INT64> to STRUCT<a INT64, b INT64>",
        ),
        (
            "SELECT CAST([] AS STRING)",
            "Invalid cast from ARRAY<INT64> to STRING",
        ),
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            format!("ERROR: {message} [at 1:13]"),
            "{sql}"
        );
    }

    assert!(
        resolved("SELECT CAST(STRUCT(1) AS STRUCT<x INT64>) AS s")
            .contains("s#1 := Literal(Struct([Int64(1)]), has_explicit_type) [STRUCT<x INT64>]")
    );
    assert_eq!(
        resolved("SELECT CAST(STRUCT(x) AS STRUCT<c INT64>) AS s FROM t").trim_end(),
        "\
QueryStmt
  output_columns:
    s := $query.s#3 [STRUCT<c INT64>]
  ProjectScan [$query.s#3]
    s#3 := MakeStruct(ColumnRef(t.x#1) [INT64]) [STRUCT<c INT64>]
    TableScan(t) [t.x#1] column_index_list=[0]",
    );
    assert!(resolved("SELECT STRUCT(NULL, 1) AS s").contains("s#1 := MakeStruct("));
    assert!(
        resolved("SELECT CAST(STRUCT(NULL, 1) AS STRUCT<x INT64, y INT64>) AS s").contains(
            "s#1 := Literal(Struct([Null, Int64(1)]), has_explicit_type) [STRUCT<x INT64, y INT64>]"
        )
    );
    assert!(
        resolved("SELECT CAST(st AS STRUCT<c INT64, d STRING>) AS s FROM nested")
            .contains("s#3 := Cast(ColumnRef(nested.st#2)")
    );

    assert_resolves(&[
        "SELECT CAST(STRUCT(1) AS STRUCT<x FLOAT64>)",
        "SELECT CAST(STRUCT(1, 'a') AS STRUCT<x BOOL, y DATE>)",
        "SELECT CAST(st AS STRUCT<c INT64, d BYTES>) FROM nested",
    ]);
    assert_service_replies(&[
        (
            "SELECT CAST(STRUCT(1) AS STRUCT<x DATE>)",
            "Invalid cast from STRUCT<INT64> to STRUCT<x DATE> at [1:13]",
        ),
        (
            "SELECT CAST(STRUCT(1, 'a') AS STRUCT<x DATE, y BOOL>)",
            "Invalid cast from STRUCT<INT64, STRING> to STRUCT<x DATE, y BOOL> at [1:13]",
        ),
        (
            "SELECT CAST(STRUCT(STRUCT(1)) AS STRUCT<x STRUCT<y DATE>>)",
            "Invalid cast from STRUCT<STRUCT<INT64>> to STRUCT<x STRUCT<y DATE>> at [1:13]",
        ),
    ]);
    assert_eq!(
        err("SELECT CAST([STRUCT(1)] AS ARRAY<STRUCT<x FLOAT64>>)").upstream_string(),
        "ERROR: Casting between arrays with incompatible element types is not supported: Invalid \
         cast from ARRAY<STRUCT<INT64>> to ARRAY<STRUCT<x FLOAT64>> [at 1:13]"
    );
    assert_eq!(
        err("SELECT CAST([1] AS ARRAY<STRING(10)>)").bigquery_string(),
        "Casting between arrays with incompatible element types is not supported: Invalid cast \
         from ARRAY<INT64> to ARRAY<STRING> at [1:13]",
        "the live service's own reply (dry run 2026-08-05); the element type parameter is valid, \
         so the cast resolution error is what answers rather than `Parameterized types are not \
         allowed in CAST expressions.`"
    );
    assert_eq!(
        err("SELECT CAST(['a'] AS ARRAY<STRING COLLATE 'und:ci'>)").upstream_string(),
        "ERROR: Type with collation name is not supported in cast [at 1:35]"
    );
    assert_eq!(
        err("SELECT CAST(STRUCT(1) AS STRUCT<a INT64> COLLATE 'und:ci')").upstream_string(),
        "ERROR: Type with collation name is not supported in cast [at 1:42]"
    );
}

#[test]
fn casting_bignumeric_to_numeric_rescales_and_rounds_half_away_from_zero() {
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
fn casting_a_decimal_to_string_is_its_canonical_image() {
    let tree = resolved(
        "SELECT CAST(NUMERIC '1.50' AS STRING), CAST(NUMERIC '-0.0' AS STRING), \
         CAST(NUMERIC '1e-9' AS STRING), CAST(BIGNUMERIC '1e-38' AS STRING), \
         CAST(BIGNUMERIC \
         '578960446186580977117854925043439539266.34992332820282019728792003956564819967' \
         AS STRING)",
    );
    for expected in [
        "Literal(String(\"1.5\"), has_explicit_type) [STRING]",
        "Literal(String(\"0\"), has_explicit_type) [STRING]",
        "Literal(String(\"0.000000001\"), has_explicit_type) [STRING]",
        "Literal(String(\"0.00000000000000000000000000000000000001\"), \
         has_explicit_type) [STRING]",
        "Literal(String(\"578960446186580977117854925043439539266\
         .34992332820282019728792003956564819967\"), has_explicit_type) [STRING]",
    ] {
        assert!(tree.contains(expected), "missing `{expected}` in:\n{tree}");
    }
}

#[test]
fn casting_a_double_to_string_is_its_round_trip_image() {
    let tree = resolved(
        "SELECT CAST(1e14 AS STRING), CAST(1e15 AS STRING), CAST(1e-4 AS STRING), \
         CAST(1e-5 AS STRING), CAST(4.94065645841247e-324 AS STRING), \
         CAST(0.33333333333333331 AS STRING), CAST(1.7976931348623157e308 AS STRING), \
         CAST(-0.0 AS STRING), CAST(1e400 AS STRING), CAST(9007199254740993.0 AS STRING)",
    );
    for expected in [
        "Literal(String(\"100000000000000\"), has_explicit_type) [STRING]",
        "Literal(String(\"1e+15\"), has_explicit_type) [STRING]",
        "Literal(String(\"0.0001\"), has_explicit_type) [STRING]",
        "Literal(String(\"1e-05\"), has_explicit_type) [STRING]",
        "Literal(String(\"4.94065645841247e-324\"), has_explicit_type) [STRING]",
        "Literal(String(\"0.33333333333333331\"), has_explicit_type) [STRING]",
        "Literal(String(\"1.7976931348623157e+308\"), has_explicit_type) [STRING]",
        "Literal(String(\"0\"), has_explicit_type) [STRING]",
        "Literal(String(\"inf\"), has_explicit_type) [STRING]",
        "Literal(String(\"9007199254740992\"), has_explicit_type) [STRING]",
    ] {
        assert!(tree.contains(expected), "missing `{expected}` in:\n{tree}");
    }
    assert!(
        resolved("SELECT SAFE_CAST(1e400 AS STRING)")
            .contains("Literal(String(\"inf\"), has_explicit_type) [STRING]")
    );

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
fn casting_a_double_literal_to_a_decimal_reparses_its_written_image() {
    let tree = resolved(
        "SELECT CAST(2.0 AS NUMERIC), CAST(-2.0 AS NUMERIC), CAST(1.5e2 AS BIGNUMERIC), \
         CAST(0.00000000049 AS NUMERIC), CAST(0.0000000005 AS NUMERIC), \
         CAST(-0.0 AS NUMERIC), CAST(5e-39 AS BIGNUMERIC), \
         CAST(12345678901234567890.123456789 AS NUMERIC)",
    );
    for expected in [
        "Literal(Decimal(\"2\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"-2\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"150\"), has_explicit_type) [BIGNUMERIC]",
        "Literal(Decimal(\"0\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"0.000000001\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"0.00000000000000000000000000000000000001\"), \
         has_explicit_type) [BIGNUMERIC]",
        "Literal(Decimal(\"12345678901234567890.123456789\"), has_explicit_type) [NUMERIC]",
    ] {
        assert!(tree.contains(expected), "missing `{expected}` in:\n{tree}");
    }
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
    for sql in [
        "SELECT CAST(1e29 AS NUMERIC)",
        "SELECT SAFE_CAST(1e29 AS NUMERIC)",
        "SELECT CAST(1e400 AS NUMERIC)",
        "SELECT SAFE_CAST(1e400 AS NUMERIC)",
        "SELECT CAST(1e39 AS BIGNUMERIC)",
    ] {
        let tree = resolved(sql);
        assert!(
            tree.contains("Cast(Literal(Float64("),
            "{sql}: the abandoned fold should have left a `Cast`, got:\n{tree}"
        );
    }
    assert!(
        resolved("SELECT SAFE_CAST('abc' AS NUMERIC)").contains("Literal(Null, has_explicit_type)"),
        "the control: a failed `CastValue` *does* fold to NULL under SAFE_CAST"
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
            "the image branch for `{spelling}`"
        );
        let inner = spelling.replace(" AS ", " AS FLOAT64) AS ");
        assert_eq!(
            folded(&format!("SELECT CAST(CAST({inner})")),
            format!("$col1#1 := Literal({from_value}"),
            "the value branch for `{spelling}`"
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

#[test]
fn casting_string_to_a_decimal_uses_from_string_rounding() {
    let tree = resolved(
        "SELECT CAST('5e-10' AS NUMERIC), CAST('-0.0000000005' AS NUMERIC), \
         CAST('5e-39' AS BIGNUMERIC), CAST('abc' AS NUMERIC), \
         SAFE_CAST('abc' AS NUMERIC)",
    );
    for expected in [
        "Literal(Decimal(\"0.000000001\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"-0.000000001\"), has_explicit_type) [NUMERIC]",
        "Literal(Decimal(\"0.00000000000000000000000000000000000001\"), \
         has_explicit_type) [BIGNUMERIC]",
        "Cast(Literal(String(\"abc\")) [STRING]) [NUMERIC]",
        "Literal(Null, has_explicit_type) [NUMERIC]",
    ] {
        assert!(tree.contains(expected), "missing `{expected}` in:\n{tree}");
    }
}

#[test]
fn a_format_clause_resolves_onto_the_cast_and_stops_the_literal_from_folding() {
    assert!(
        resolved("SELECT CAST(1 AS STRING FORMAT '9') AS s").contains(
            "s#1 := Cast(Literal(Int64(1)) [INT64], format=Literal(String(\"9\")) [STRING]) \
             [STRING]"
        ),
        "a literal is converted only when no format is written, so a written FORMAT keeps \
         the Cast node that `SELECT CAST(1 AS STRING)` folds away entirely",
    );
    assert!(
        resolved(
            "SELECT CAST(TIMESTAMP '2020-01-01 00:00:00' AS STRING FORMAT 'YYYY' \
             AT TIME ZONE 'UTC') AS s"
        )
        .contains(
            "format=Literal(String(\"YYYY\")) [STRING], time_zone=Literal(String(\"UTC\")) \
             [STRING]"
        ),
    );
    assert!(
        resolved("SELECT CAST('a' AS BYTES FORMAT NULL) AS b")
            .contains("format=Literal(Null) [STRING]"),
        "an untyped NULL format coerces to STRING without becoming has_explicit_type",
    );
}

#[test]
fn a_format_clause_is_refused_for_the_type_pairs_get_cast_format_map_does_not_hold() {
    assert_upstream_replies(&[
        (
            "SELECT CAST('a' AS BOOL FORMAT 'hex')",
            "ERROR: FORMAT is not allowed for cast from STRING to BOOL [at 1:25]",
        ),
        (
            "SELECT CAST('a' AS STRING FORMAT 'hex')",
            "ERROR: FORMAT is not allowed for cast from STRING to STRING [at 1:27]",
        ),
        (
            "SELECT CAST(1 AS INT64 FORMAT '9')",
            "ERROR: FORMAT is not allowed for cast from INT64 to INT64 [at 1:24]",
        ),
        (
            "SELECT CAST(TRUE AS STRING FORMAT '9')",
            "ERROR: FORMAT is not allowed for cast from BOOL to STRING [at 1:28]",
        ),
        (
            "SELECT CAST('a' AS BYTES FORMAT 123)",
            "ERROR: FORMAT expression should return type STRING, but returns INT64 [at 1:33]",
        ),
        (
            "SELECT CAST('a' AS BYTES FORMAT CAST(NULL AS INT64))",
            "ERROR: FORMAT expression should return type STRING, but returns INT64 [at 1:33]",
        ),
        (
            "SELECT CAST('a' AS BYTES FORMAT 'hex' AT TIME ZONE 'UTC')",
            "ERROR: AT TIME ZONE is not allowed for cast from STRING to BYTES [at 1:52]",
        ),
        (
            "SELECT CAST('a' AS TIMESTAMP FORMAT 'abc' AT TIME ZONE 1)",
            "ERROR: AT TIME ZONE expression should return type STRING, but returns INT64 \
             [at 1:56]",
        ),
    ]);
}
