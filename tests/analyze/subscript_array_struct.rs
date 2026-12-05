use super::{
    assert_analysis_messages, assert_messages, assert_resolved_contains,
    assert_service_replies_with_evidence, assert_upstream_replies, catalog, err, resolved,
};
use bigquerysql::{
    AnalyzeOptions, Column, Error, QueryParameters, SimpleCatalog, SimpleTable, Type,
};
use bigquerysql::{analyze, analyze_with};

#[test]
fn array_subscript_lowers_to_its_position_builtin() {
    for (sql, builtin) in [
        ("SELECT arr[ORDINAL(1)] FROM nested", "$array_at_ordinal"),
        (
            "SELECT arr[SAFE_OFFSET(0)] FROM nested",
            "$safe_array_at_offset",
        ),
        (
            "SELECT arr[safe_ordinal(1)] FROM nested",
            "$safe_array_at_ordinal",
        ),
    ] {
        assert!(resolved(sql).contains(builtin), "{sql}");
    }
    let e = err("SELECT arr[OFFSET('a')] FROM nested");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Array position in [] must be coercible to INT64 type, but has type STRING"),
        "{e:?}"
    );
    let e = err("SELECT arr[KEY(1)] FROM nested");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Only proto maps can be accessed using KEY or SAFE_KEY; tried to use map accessor on ARRAY<INT64>"),
        "{e:?}"
    );
    let e = err("SELECT arr[KEY(nosuch)] FROM nested");
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Unrecognized name: nosuch"),
        "{e:?}"
    );
    assert_eq!(
        err("SELECT arr[(1).OFFSET(0)] FROM nested").upstream_string(),
        "ERROR: OFFSET is not a function. It can only be used for array element access \
         using array[OFFSET(position)] [at 1:16]",
        "`SELECT [1,2,3][(1).OFFSET()]` dry-runs to exactly this against \
         bigquerytest-503519 (2026-08-02)",
    );
}

#[test]
fn subscript_forms_the_service_settled() {
    assert!(
        resolved("SELECT arr[0] FROM nested").contains("$array_at_offset"),
        "bare array access resolves"
    );
    for sql in [
        "SELECT st[0] FROM nested",
        "SELECT st[OFFSET(0)] FROM nested",
        "SELECT st[ORDINAL(1)] FROM nested",
        "SELECT st[SAFE_OFFSET(0)] FROM nested",
    ] {
        assert_eq!(
            resolved(sql).trim_end(),
            "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#3 [INT64]
  ProjectScan [$query.$col1#3]
    $col1#3 := GetStructField(ColumnRef(nested.st#2) [STRUCT<a INT64, b STRING>], 0, positional) [INT64]
    TableScan(nested) [nested.st#2] column_index_list=[1]",
            "{sql}"
        );
    }
    assert_analysis_messages(&[
        (
            "SELECT label[OFFSET(0)] FROM t",
            "Subscript access using [OFFSET()] is not supported on values of type STRING",
        ),
        (
            "SELECT label[SAFE_KEY('a')] FROM t",
            "Subscript access using [SAFE_KEY()] is not supported on values of type STRING",
        ),
        (
            "SELECT st[5] FROM nested",
            "Field offset 5 is out of bounds in STRUCT<a INT64, b STRING>",
        ),
        (
            "SELECT st[ORDINAL(0)] FROM nested",
            "Field ordinal 0 is out of bounds in STRUCT<a INT64, b STRING>",
        ),
        (
            "SELECT st[OFFSET(x)] FROM nested, t",
            "Field element access is only supported for literal integer positions",
        ),
        (
            "SELECT st[KEY('a')] FROM nested",
            "Field access must be OFFSET, SAFE_OFFSET, ORDINAL or SAFE_ORDINAL.",
        ),
        (
            "SELECT arr[OFFSET(DISTINCT 0)] FROM nested",
            "OFFSET is not a function. It can only be used for array element access using \
             array[OFFSET(position)]",
        ),
    ]);
}

#[test]
fn struct_field_access_resolves_to_get_struct_field() {
    assert!(resolved("SELECT st.b FROM nested").contains("b := $query.b#3 [STRING]"));
    assert!(resolved("SELECT st.A FROM nested").contains("GetStructField"));
    assert!(resolved("SELECT STRUCT(1 AS a).a").contains(
        "a#1 := GetStructField(Literal(Struct([Int64(1)])) [STRUCT<a INT64>], 0) [INT64]"
    ));
    assert_messages(&[
        (
            "SELECT st.(a) FROM nested",
            "Generalized field access is not supported on expressions of type \
             STRUCT<a INT64, b STRING>",
        ),
        (
            "SELECT x.(a.b) FROM t",
            "Generalized field access is not supported on expressions of type INT64",
        ),
    ]);
    assert_analysis_messages(&[
        (
            "SELECT st.nope FROM nested",
            "Field name nope does not exist in STRUCT<a INT64, b STRING>",
        ),
        (
            "SELECT x.field FROM t",
            "Cannot access field field on a value with type INT64",
        ),
        (
            "SELECT arr.a FROM nested",
            "Cannot access field a on a value with type ARRAY<INT64>",
        ),
    ]);
    let e = err("SELECT STRUCT(1 AS a, 2 AS A).a");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Struct field name a is ambiguous"),
        "{e:?}"
    );
    let e = err("SELECT (1, 2).a");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Field name a does not exist in STRUCT<INT64, INT64>"),
        "{e:?}"
    );
}

#[test]
fn field_access_on_a_json_value() {
    for sql in [
        "SELECT json_col['x'].a FROM JSONTable",
        "SELECT json_col.`a b` FROM JSONTable",
        "SELECT CAST(NULL AS JSON).`é—`",
    ] {
        assert!(
            resolved(sql).contains("GetJsonField"),
            "{sql} should resolve to a GetJsonField"
        );
    }
    assert_upstream_replies(&[
        (
            "SELECT CAST(NULL AS JSON).a AS a FROM UNNEST([1]) GROUP BY 1",
            "ERROR: Grouping by expressions of type JSON is not allowed [at 1:60]",
        ),
        (
            "SELECT CAST(NULL AS JSON).a AS a FROM UNNEST([1]) ORDER BY 1",
            "ERROR: ORDER BY does not support expressions of type JSON [at 1:60]",
        ),
    ]);
}

#[test]
fn all_literal_array_constructor_folds_into_an_array_literal() {
    assert_eq!(
        resolved("SELECT ARRAY[1, 2, 3] AS a").trim_end(),
        resolved("SELECT [1, 2, 3] AS a").trim_end(),
    );
    for sql in ["SELECT [] AS a", "SELECT [NULL] AS a"] {
        assert!(
            resolved(sql).contains("a := $query.a#1 [ARRAY<INT64>]"),
            "{sql}"
        );
    }
    assert!(
        resolved("SELECT [1, NULL, 3] AS a")
            .contains("Literal(Array([Int64(1), Null, Int64(3)])) [ARRAY<INT64>]")
    );
}

#[test]
fn make_array_result_type_comes_from_the_dominant_coerced_argument() {
    assert!(
        resolved("SELECT ARRAY<STRUCT<x INT64>>[STRUCT(1 AS X)]").contains(
            "Literal(Array([Struct([Int64(1)])]), has_explicit_type) \
                 [ARRAY<STRUCT<x INT64>>]"
        )
    );

    let one = resolved(
        "SELECT ARRAY<STRUCT<x INT64>>[s] \
         FROM (SELECT STRUCT(x AS X) AS s FROM t)",
    );
    assert!(one.contains(
        "$make_array(ColumnRef($subquery1.s#3) [STRUCT<X INT64>]) \
         [ARRAY<STRUCT<X INT64>>]"
    ));

    let from = "(SELECT STRUCT(x AS X) AS s, STRUCT(x AS xX) AS u FROM t)";
    let s_first = resolved(&format!("SELECT ARRAY<STRUCT<x INT64>>[s, u] FROM {from}"));
    assert!(s_first.contains("[ARRAY<STRUCT<X INT64>>]"));
    let u_first = resolved(&format!("SELECT ARRAY<STRUCT<x INT64>>[u, s] FROM {from}"));
    assert!(u_first.contains("[ARRAY<STRUCT<x INT64>>]"));
}

#[test]
fn array_element_type_is_the_common_supertype_of_the_elements() {
    assert!(
        resolved("SELECT [1, 2.5] AS a")
            .contains("Literal(Array([Float64(1.0), Float64(2.5)])) [ARRAY<FLOAT64>]")
    );
    assert!(resolved("SELECT [x, 2.5] AS a FROM t").contains(
        "$make_array(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [ARRAY<FLOAT64>]"
    ));
    assert_analysis_messages(&[
        (
            "SELECT ['a', b'b']",
            "Array elements of types {STRING, BYTES} do not have a common supertype",
        ),
        (
            "SELECT ['a', 3]",
            "Array elements of types {INT64, STRING} do not have a common supertype",
        ),
        (
            "SELECT [1, 'a', NULL]",
            "Array elements of types {INT64, NULL, STRING} do not have a common supertype",
        ),
        (
            "SELECT [(1, 2), (1, 2, 3)]",
            "Array elements of types {STRUCT<INT64, INT64, INT64>, STRUCT<INT64, INT64>} do not have a common supertype",
        ),
        (
            "SELECT [STRUCT(1), 2]",
            "Array elements of types {INT64, STRUCT<INT64>} do not have a common supertype",
        ),
        (
            "SELECT [x, 1, 'a'] FROM t",
            "Array elements of types {INT64, INT64, STRING} do not have a common supertype",
        ),
        (
            "SELECT [1, 'a', CAST('b' AS STRING)]",
            "Array elements of types {INT64, STRING, STRING} do not have a common supertype",
        ),
        (
            "SELECT [CAST(NULL AS INT64), 1, 'a']",
            "Array elements of types {INT64, INT64, STRING} do not have a common supertype",
        ),
    ]);
    for sql in [
        "SELECT [[1]]",
        "SELECT [arr] FROM nested",
        "SELECT [[1], nosuch]",
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. }
                if message == "Cannot construct array with element type ARRAY<INT64> because nested arrays are not supported"),
            "{sql}: {e:?}"
        );
    }
    assert!(resolved("SELECT [CAST(1 AS NUMERIC), 2] AS a").contains(
        "Literal(Array([Decimal(\"1\"), Decimal(\"2\")]), has_explicit_type) [ARRAY<NUMERIC>]"
    ));
}

#[test]
fn array_type_diagnostics_keep_a_parameter_apart_from_a_column() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([(
        "test_param_string",
        Type::String,
    )]));
    let simple_types = SimpleCatalog::new().with_table(SimpleTable::new(
        "SimpleTypes",
        vec![Column::new("string", Type::String)],
    ));
    let error = analyze_with(
        "SELECT [string, @test_param_string, 1] FROM SimpleTypes",
        &simple_types,
        &options,
    )
    .expect_err("the elements have no common supertype");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Array elements of types {INT64, STRING, STRING} do not have a common supertype \
         [at 1:8]",
        "BigQuery dry run on 2026-11-07 of the same shape with a STRING parameter and column"
    );
}

#[test]
fn an_array_of_structs_supertypes_field_by_field_from_the_dominant_argument() {
    assert_resolved_contains(&[
        (
            "SELECT [STRUCT(5.0 AS x, 1.0 AS y), STRUCT(5.0, 2.0)]",
            "Literal(Array([Struct([Float64(5.0), Float64(1.0)]), \
             Struct([Float64(5.0), Float64(2.0)])])) [ARRAY<STRUCT<x FLOAT64, y FLOAT64>>]",
        ),
        (
            "SELECT [STRUCT(1 AS a), STRUCT(1.5 AS b)]",
            "Literal(Array([Struct([Float64(1.0)]), Struct([Float64(1.5)])])) \
             [ARRAY<STRUCT<a FLOAT64>>]",
        ),
        (
            "SELECT [STRUCT(1 AS a), STRUCT(2 AS b)]",
            "Literal(Array([Struct([Int64(1)]), Struct([Int64(2)])])) [ARRAY<STRUCT<a INT64>>]",
        ),
        (
            "SELECT [STRUCT(2 AS b), STRUCT(1 AS a)]",
            "Literal(Array([Struct([Int64(2)]), Struct([Int64(1)])])) [ARRAY<STRUCT<b INT64>>]",
        ),
        (
            "SELECT [STRUCT(STRUCT(1 AS i) AS s), STRUCT(STRUCT(2 AS j))]",
            "Literal(Array([Struct([Struct([Int64(1)])]), Struct([Struct([Int64(2)])])])) \
             [ARRAY<STRUCT<s STRUCT<i INT64>>>]",
        ),
        (
            "SELECT [STRUCT(NULL AS s, 1 AS k), STRUCT(STRUCT(2 AS j), 2)]",
            "$make_array(MakeStruct(Literal(Null) [STRUCT<INT64>], Literal(Int64(1)) [INT64]) \
             [STRUCT<s STRUCT<INT64>, k INT64>], \
             Literal(Struct([Struct([Int64(2)]), Int64(2)])) [STRUCT<s STRUCT<INT64>, k INT64>]) \
             [ARRAY<STRUCT<s STRUCT<INT64>, k INT64>>]",
        ),
        (
            "SELECT [STRUCT(NULL AS q), STRUCT(1 AS b)]",
            "$make_array(MakeStruct(Literal(Null) [INT64]) [STRUCT<q INT64>], \
             Literal(Struct([Int64(1)])) [STRUCT<q INT64>]) [ARRAY<STRUCT<q INT64>>]",
        ),
        (
            "SELECT [STRUCT(1 AS k, 10 AS v), STRUCT(1, NULL), STRUCT(2, 20)]",
            "$make_array(Literal(Struct([Int64(1), Int64(10)])) [STRUCT<k INT64, v INT64>], \
             MakeStruct(Literal(Int64(1)) [INT64], Literal(Null) [INT64]) \
             [STRUCT<k INT64, v INT64>], \
             Literal(Struct([Int64(2), Int64(20)])) [STRUCT<k INT64, v INT64>]) \
             [ARRAY<STRUCT<k INT64, v INT64>>]",
        ),
        (
            "SELECT [STRUCT(1 AS a, 'x' AS b), STRUCT(NULL, NULL)]",
            "$make_array(Literal(Struct([Int64(1), String(\"x\")])) [STRUCT<a INT64, b STRING>], \
             MakeStruct(Literal(Null) [INT64], Literal(Null) [STRING]) \
             [STRUCT<a INT64, b STRING>]) [ARRAY<STRUCT<a INT64, b STRING>>]",
        ),
    ]);

    for sql in [
        "SELECT [STRUCT(NULL, NULL), STRUCT(1 AS a, 'x' AS b)]",
        "SELECT [NULL, STRUCT(NULL, NULL), STRUCT(1 AS a, 'x' AS b)]",
    ] {
        assert!(
            err(sql)
                .upstream_string()
                .contains("do not have a common supertype"),
            "{sql}"
        );
    }
}

#[test]
fn in_unnest_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT 1 IN UNNEST('x')",
            "ERROR: Second argument of IN UNNEST must be an array but was STRING [at 1:10]",
        ),
        (
            "SELECT geo1 IN UNNEST([geo2]) FROM GeographyTable",
            "ERROR: First argument to IN UNNEST of type GEOGRAPHY does not support equality \
             comparison [at 1:13]",
        ),
        (
            "SELECT 1 IN UNNEST([geo1]) FROM GeographyTable",
            "ERROR: Second argument to IN UNNEST of type ARRAY<GEOGRAPHY> is not supported \
             because array element type is not equality comparable [at 1:10]",
        ),
        (
            "SELECT 1 IN UNNEST(['a'])",
            "ERROR: No matching signature for operator IN UNNEST for argument types: INT64, \
             ARRAY<STRING> [at 1:10]",
        ),
        (
            "SELECT 1 IN UNNEST([1],[2])",
            "ERROR: UNNEST expression used with IN operator does not allow multiple arguments \
             [at 1:24]",
        ),
        (
            "SELECT 1 IN UNNEST([1] AS a)",
            "ERROR: UNNEST expression used with IN operator does not allow argument aliases \
             inside UNNEST [at 1:24]",
        ),
    ]);
}

#[test]
fn an_array_templated_slot_coerces_its_element_modulo_struct_field_names() {
    assert_eq!(
        resolved("SELECT struct<a int64>(1) IN UNNEST(x) FROM (SELECT [struct<c int64>(1)] AS x)")
            .trim_end(),
        "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#2 [BOOL]
  ProjectScan [$query.$col1#2]
    $col1#2 := $in_array(Literal(Struct([Int64(1)]), has_explicit_type) [STRUCT<a INT64>], \
Cast(ColumnRef($subquery1.x#1) [ARRAY<STRUCT<c INT64>>]) [ARRAY<STRUCT<a INT64>>]) [BOOL]
    ProjectScan [$subquery1.x#1]
      x#1 := Literal(Array([Struct([Int64(1)])]), has_explicit_type) [ARRAY<STRUCT<c INT64>>]
      SingleRowScan",
        "two STRUCT types differing only in field names are implicitly coercible, so the \
         resolver inserts the cast; the service accepts this outright (dry run 2026-08-04)"
    );

    for sql in [
        "SELECT struct<a int64, b string>(1, 'a') IN UNNEST((SELECT ARRAY_AGG(struct<c int64, \
         d string>(x, y)) FROM UNNEST([STRUCT(1 AS x, 'a' AS y)])))",
        "SELECT struct<a int64>(1) IN UNNEST([struct<c int64>(1)])",
        "SELECT struct<a int64>(1) NOT IN UNNEST([struct<c int64>(1)])",
        "SELECT struct<c int64>(1) IN UNNEST([struct<a int64>(1)])",
        "SELECT struct<a int64>(1) IN UNNEST([struct<c float64>(1.0)])",
        "SELECT struct<a struct<b int64>>(struct<b int64>(1)) IN \
         UNNEST([struct<c struct<d int64>>(struct<d int64>(1))])",
        "SELECT ARRAY_CONCAT([struct<a int64>(1)], [struct<c int64>(2)])",
        "SELECT [struct<a int64>(1)] || [struct<c int64>(2)]",
    ] {
        analyze(sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "the service accepts each of these outright (dry runs 2026-08-04); the condition \
                 is the ARRAY<T1> slot and not `IN UNNEST`. Got {e:?} for {sql}"
            )
        });
    }

    assert_service_replies_with_evidence(
        &[
            (
                "SELECT struct<a int64>(1) IN UNNEST([struct<c string>('x')])",
                "No matching signature for operator IN UNNEST for argument types: STRUCT<a INT64>, \
                 ARRAY<STRUCT<c STRING>> at [1:27]",
            ),
            (
                "SELECT 1.0 IN UNNEST([1])",
                "No matching signature for operator IN UNNEST for argument types: FLOAT64, \
                 ARRAY<INT64> at [1:12]",
            ),
            (
                "SELECT ARRAY_CONCAT([1], [1.0])",
                "No matching signature for function ARRAY_CONCAT\n  \
                 Argument types: ARRAY<INT64>, ARRAY<FLOAT64>\n  \
                 Signature: ARRAY_CONCAT(ARRAY<T1>, [ARRAY<T1>, ...])\n    \
                 Unable to coerce type ARRAY<INT64> to inferred array type ARRAY<FLOAT64> for \
                 argument <array<T1>> at [1:8]",
            ),
            (
                "SELECT ARRAY_INCLUDES_ALL([1], [1.0])",
                "No matching signature for function ARRAY_INCLUDES_ALL\n  \
                 Argument types: ARRAY<INT64>, ARRAY<FLOAT64>\n  \
                 Signature: ARRAY_INCLUDES_ALL(ARRAY<T1>, ARRAY<T1>)\n    \
                 Unable to coerce type ARRAY<INT64> to inferred array type ARRAY<FLOAT64> for \
                 argument <array<T1>> at [1:8]",
            ),
            (
                "SELECT RANGE_BUCKET(1.0, [1, 2])",
                "No matching signature for function RANGE_BUCKET\n  \
                 Argument types: FLOAT64, ARRAY<INT64>\n  \
                 Signature: RANGE_BUCKET(T1, ARRAY<T1>)\n    \
                 Unable to coerce type ARRAY<INT64> to inferred array type ARRAY<FLOAT64> for \
                 argument <array<T1>> at [1:8]",
            ),
        ],
        "ARRAY<INT64> does not coerce to ARRAY<FLOAT64> in any of these slots; every reply \
         is the service's for that exact statement (dry runs 2026-08-04)",
    );
}
