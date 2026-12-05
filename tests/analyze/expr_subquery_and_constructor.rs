use super::{
    assert_analysis_error, assert_resolved_contains, assert_unsupported, assert_upstream_replies,
    assert_upstream_replies_with_evidence, err, resolved,
};

#[test]
fn expression_subqueries_resolve_into_one_node_per_kind() {
    assert_resolved_contains(&[
        ("SELECT (SELECT 1)", "SubqueryExpr(SCALAR) [INT64]"),
        ("SELECT EXISTS(SELECT 2)", "SubqueryExpr(EXISTS) [BOOL]"),
        (
            "SELECT ARRAY(SELECT 3)",
            "SubqueryExpr(ARRAY) [ARRAY<INT64>]",
        ),
        ("SELECT 1 IN (SELECT 4)", "SubqueryExpr(IN) [BOOL]"),
    ]);

    let negated = resolved("SELECT 1 NOT IN (SELECT 4)");
    assert!(
        negated.contains("$not(SubqueryExpr(IN) [BOOL]"),
        "{negated}"
    );
}

#[test]
fn a_correlated_subquery_lists_the_columns_it_reads_from_outside() {
    assert!(!resolved("SELECT (SELECT Key FROM KeyValue) FROM t").contains("parameter_list"));

    let twice = resolved("SELECT (SELECT Key + Key) FROM KeyValue");
    assert_eq!(twice.matches("parameter_list: KeyValue.Key#1\n").count(), 1);

    let nested =
        resolved("SELECT (SELECT (SELECT a.x + kv.Key FROM t b) FROM t a) FROM KeyValue kv");
    assert_eq!(nested.matches("parameter_list:").count(), 2);
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1\n"),
        "{nested}"
    );
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1 (correlated), t.x#3\n"),
        "the inner subquery reads `kv.Key` two levels out and `a.x` one, so its own \
         parameter_list marks the first correlated and the second not:\n{nested}"
    );
}

#[test]
fn subquery_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT (SELECT Key, Value FROM KeyValue)",
            "ERROR: Scalar subquery cannot have more than one column unless using SELECT AS \
             STRUCT to build STRUCT values [at 1:8]",
        ),
        (
            "SELECT ARRAY(SELECT Key, Value FROM KeyValue)",
            "ERROR: ARRAY subquery cannot have more than one column unless using SELECT AS \
             STRUCT to build STRUCT values [at 1:8]",
        ),
        (
            "SELECT 1 IN (SELECT Key, Value FROM KeyValue)",
            "ERROR: Subquery of type IN must have only one output column [at 1:14]",
        ),
        (
            "SELECT ARRAY(SELECT ARRAY(SELECT Key FROM KeyValue) FROM KeyValue)",
            "ERROR: Cannot use array subquery with column of type ARRAY<INT64> because nested \
             arrays are not supported [at 1:8]",
        ),
        (
            "SELECT 1 IN (SELECT Value FROM KeyValue)",
            "ERROR: Cannot execute IN subquery with uncomparable types INT64 and STRING [at 1:8]",
        ),
        (
            "SELECT NULL IN (SELECT Value FROM KeyValue)",
            "ERROR: Cannot execute IN subquery with uncomparable types INT64 and STRING [at 1:8]",
        ),
    ]);

    assert!(
        resolved("SELECT EXISTS(SELECT Key, Value FROM KeyValue)")
            .contains("Key#1, KeyValue.Value#2")
    );
}

#[test]
fn an_undeclared_query_parameter_is_an_analysis_error() {
    assert_analysis_error(&["SELECT @p", "SELECT ?"]);
}

#[test]
fn a_nested_unpack_is_refused_at_the_unpack_without_the_parse_tree_dump() {
    assert_upstream_replies_with_evidence(
        &[
            (
                "SELECT ABS(**COLUMNS(['a'])) FROM (SELECT 1 AS a)",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:12]",
            ),
            (
                "SELECT 1 + **COLUMNS(['a']) FROM (SELECT 1 AS a)",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:12]",
            ),
            (
                "SELECT a FROM (SELECT 1 AS a) WHERE **COLUMNS(['a'])",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:37]",
            ),
            (
                "SELECT a FROM (SELECT 1 AS a) ORDER BY **COLUMNS(['a'])",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:40]",
            ),
            (
                "SELECT a FROM (SELECT 1 AS a) GROUP BY ABS(**COLUMNS(['a']))",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:44]",
            ),
            (
                "SELECT * FROM UNNEST(**COLUMNS(['a']))",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:22]",
            ),
            (
                "FROM (SELECT 1 AS a) |> SET a = **COLUMNS(['a'])",
                "ERROR: Unhandled expression for node kind UnpackExpression [at 1:33]",
            ),
            (
                "SELECT nosuch + **COLUMNS(['a']) FROM (SELECT 1 AS a)",
                "ERROR: Unrecognized name: nosuch [at 1:8]",
            ),
        ],
        "real_bigquery on 2026-11-08 answers each nested unpack with `Unhandled expression for \
         node kind UnpackExpression:`, a dump of the unpack's parse tree, and the position of \
         the `**`; this port renders the phrase without the dump",
    );
}

#[test]
fn the_typed_constructors_take_their_types_from_the_written_type() {
    assert!(
        resolved("SELECT ARRAY<FLOAT64>[x] AS a FROM t").contains(
            "a#3 := $make_array(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64]) [ARRAY<FLOAT64>]"
        )
    );
    assert!(
        resolved("SELECT STRUCT<a FLOAT64, b STRING>(x, label) AS s FROM t").contains(
            "s#3 := MakeStruct(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], \
             ColumnRef(t.label#2) [STRING]) [STRUCT<a FLOAT64, b STRING>]"
        )
    );
}

#[test]
fn the_typed_constructor_rejections_are_the_services() {
    let cases: &[(&str, &str, usize)] = &[
        (
            "SELECT ARRAY<INT64>['a']",
            "Array element type STRING does not coerce to INT64",
            21,
        ),
        (
            "SELECT ARRAY<STRING>[b'abc']",
            "Array element type BYTES does not coerce to STRING",
            22,
        ),
        (
            "SELECT STRUCT<INT64>('a')",
            "Struct field 1 has type STRING which does not coerce to INT64",
            22,
        ),
        (
            "SELECT STRUCT<INT64,STRING>(1)",
            "STRUCT type has 2 fields but constructor call has 1 fields",
            8,
        ),
        (
            "SELECT STRUCT<x INT64>(1 AS y)",
            "STRUCT constructors cannot specify both an explicit type and field names with AS",
            29,
        ),
        (
            "SELECT ARRAY<ARRAY<INT64>>[]",
            "Arrays of arrays are not supported",
            8,
        ),
        (
            "SELECT ARRAY<INT64>[[1]]",
            "Cannot construct array with element type ARRAY<INT64> because nested arrays are not \
             supported",
            21,
        ),
        (
            "SELECT ARRAY<STRING(10)>['a']",
            "Parameterized types are not supported in literal value construction",
            20,
        ),
        (
            "SELECT STRUCT<a STRING COLLATE 'und:ci'>('a')",
            "Type with collation name is not supported in literal value construction",
            24,
        ),
        (
            "SELECT STRUCT<int64 int32>(1)",
            "Type not found: int32; Did you mean to define the STRUCT field as `int32 int64` \
             instead? ",
            21,
        ),
        ("SELECT STRUCT<a int32>(1)", "Type not found: int32", 17),
        (
            "SELECT ARRAY<STRUCT<a INT64>>[(1,2)]",
            "Array element type STRUCT<INT64, INT64> does not coerce to STRUCT<a INT64>",
            31,
        ),
        (
            "SELECT ARRAY<INT64>[STRUCT(1 AS b)]",
            "Array element type STRUCT<b INT64> does not coerce to INT64",
            21,
        ),
        (
            "SELECT STRUCT<a INT64>(STRUCT(1 AS b))",
            "Struct field 1 has type STRUCT<b INT64> which does not coerce to INT64",
            24,
        ),
        (
            "SELECT STRUCT<ARRAY<INT64>>(1)",
            "Struct field 1 has type INT64 which does not coerce to ARRAY<INT64>",
            29,
        ),
        (
            "SELECT STRUCT<ARRAY<INT64>>([1.5])",
            "Struct field 1 has type ARRAY<FLOAT64> which does not coerce to ARRAY<INT64>",
            29,
        ),
        (
            "SELECT ARRAY<STRING>[(1+2)]",
            "Array element type INT64 does not coerce to STRING",
            23,
        ),
        (
            "SELECT STRUCT<a STRUCT<x INT64>>((1))",
            "Struct field 1 has type INT64 which does not coerce to STRUCT<x INT64>",
            35,
        ),
        (
            "SELECT STRUCT<x ARRAY<STRING>>(ARRAY<INT64>[])",
            "Struct field 1 has type ARRAY<INT64> which does not coerce to ARRAY<STRING>",
            32,
        ),
        (
            "SELECT ARRAY<DATE>[CAST('2020-01-01' AS STRING)]",
            "Array element type STRING does not coerce to DATE",
            20,
        ),
        (
            "SELECT ARRAY<NUMERIC>[CAST(1.5 AS FLOAT64)]",
            "Array element type FLOAT64 does not coerce to NUMERIC",
            23,
        ),
    ];
    for (sql, message, column) in cases {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            format!("ERROR: {message} [at 1:{column}]"),
            "{sql}"
        );
    }
}

#[test]
fn a_value_directed_coercion_reaches_nested_struct_fields() {
    for (sql, decimal) in [
        ("SELECT ARRAY<NUMERIC>[1.5]", "Array([Decimal(\"1.5\")])"),
        (
            "SELECT STRUCT<BIGNUMERIC>(1.5)",
            "Struct([Decimal(\"1.5\")])",
        ),
    ] {
        assert!(
            resolved(sql).contains(decimal),
            "the service accepts `{sql}` (dry run, 2026-08-04)"
        );
    }
    for (sql, ty) in [
        (
            "SELECT STRUCT<x STRUCT<a NUMERIC>>(STRUCT(1.5 AS b))",
            "[STRUCT<x STRUCT<a NUMERIC>>]",
        ),
        (
            "SELECT ARRAY<STRUCT<a DATE>>[STRUCT('2020-01-01' AS b)]",
            "[ARRAY<STRUCT<a DATE>>]",
        ),
    ] {
        assert!(
            resolved(sql).contains(ty),
            "the service accepts `{sql}` (dry run, 2026-08-04)"
        );
    }
}

#[test]
fn a_literal_does_not_vote_on_the_candidate_supertype() {
    for (sql, decimal) in [
        ("SELECT COALESCE(CAST(NULL AS NUMERIC), 1.5)", "[NUMERIC]"),
        ("SELECT IF(true, CAST(NULL AS NUMERIC), 1.5)", "[NUMERIC]"),
        ("SELECT GREATEST(CAST(NULL AS NUMERIC), 1.5)", "[NUMERIC]"),
        (
            "SELECT LEAST(CAST(NULL AS BIGNUMERIC), 1.5)",
            "[BIGNUMERIC]",
        ),
        ("SELECT [CAST(NULL AS NUMERIC), 1.5]", "[ARRAY<NUMERIC>]"),
        (
            "SELECT (SELECT CAST(NULL AS NUMERIC)) UNION ALL (SELECT 1.5)",
            "[NUMERIC]",
        ),
    ] {
        assert!(
            resolved(sql).contains(decimal),
            "the service accepts `{sql}` (dry run, 2026-08-04); the FLOAT64 literal takes the \
             decimal side's type"
        );
    }
    assert_unsupported(&[
        "SELECT IF(true, CAST(NULL AS NUMERIC), 1e300)",
        "SELECT [CAST(NULL AS BIGNUMERIC), 1e300]",
    ]);

    assert!(resolved("SELECT IF(true, 1, 1.5)").contains("[FLOAT64]"));
    assert!(resolved("SELECT [1, 1.5]").contains("[ARRAY<FLOAT64>]"));
    assert!(resolved("SELECT 1 > 1.5").contains("[FLOAT64]"));
    assert!(resolved("SELECT COALESCE(CAST(1 AS NUMERIC), 2)").contains("[NUMERIC]"));
    assert!(resolved("SELECT CAST(1 AS NUMERIC) > 1").contains("$greater"));
}

#[test]
fn a_third_operand_with_no_supertype_outranks_the_literal_coercion_failure() {
    let at = |sql: &str| err(sql).upstream_string();
    assert_eq!(
        at("SELECT ['a', true, DATE '2020-01-01']"),
        "ERROR: Array elements of types {BOOL, STRING, DATE} do not have a common supertype \
         [at 1:8]",
    );
    assert_eq!(
        at("SELECT CASE WHEN true THEN 'a' WHEN false THEN true ELSE DATE '2020-01-01' END"),
        "ERROR: No matching signature for operator CASE; all THEN/ELSE arguments must be \
         coercible to a common type but found: BOOL, DATE, STRING; actual argument types \
         (WHEN THEN) ELSE: (BOOL STRING) (BOOL BOOL) DATE [at 1:8]",
    );
    assert_eq!(
        at("SELECT DATE '2020-01-01' IN ('a', true)"),
        "ERROR: No matching signature for operator IN for argument types DATE and \
         {BOOL, STRING} [at 1:26]",
    );
    assert_eq!(
        at("SELECT COALESCE('a', true, DATE '2020-01-01')"),
        "ERROR: No matching signature for function COALESCE\n  \
         Argument types: STRING, BOOL, DATE\n  \
         Signature: COALESCE([T1, ...])\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {BOOL, STRING, DATE} [at 1:8]",
    );
    assert_eq!(
        at("SELECT DATE '2020-01-01' BETWEEN 'a' AND true"),
        "ERROR: No matching signature for operator BETWEEN\n  \
         Argument types: DATE, STRING, BOOL\n  \
         Signature: (T1) BETWEEN (T1) AND (T1)\n    \
         Unable to find common supertype for templated argument <T1>\n      \
         Input types for <T1>: {BOOL, STRING, DATE} [at 1:26]",
    );
    assert_eq!(
        err("SELECT ['a', DATE '2020-01-01']").bigquery_string(),
        r#"Could not cast literal "a" to type DATE at [1:9]"#,
        "with a supertype to coerce to, the element's own conversion failure answers, \
         positioned at the element (dry run 2026-08-12) rather than at the array"
    );
}

#[test]
fn a_templated_array_slot_infers_from_the_non_literal_member() {
    let e = err("SELECT ARRAY_CONCAT([1.5], [CAST(1 AS NUMERIC)])");
    assert_eq!(
        e.upstream_string(),
        "ERROR: No matching signature for function ARRAY_CONCAT\n  \
         Argument types: ARRAY<FLOAT64>, ARRAY<NUMERIC>\n  \
         Signature: ARRAY_CONCAT(ARRAY<T1>, [ARRAY<T1>, ...])\n    \
         Unable to coerce type ARRAY<FLOAT64> to inferred array type ARRAY<NUMERIC> \
         for argument <array<T1>> [at 1:8]",
    );
}

#[test]
fn a_written_type_is_what_the_empty_array_takes() {
    assert!(
        resolved("SELECT STRUCT<x ARRAY<STRUCT<a INT64>>>([])")
            .contains("[STRUCT<x ARRAY<STRUCT<a INT64>>>]")
    );
    assert_upstream_replies(&[
        (
            "SELECT STRUCT<INT64>([])",
            "ERROR: Could not cast literal [] to type INT64 [at 1:22]",
        ),
        (
            "SELECT STRUCT<x STRING>([])",
            "ERROR: Could not cast literal [] to type STRING [at 1:25]",
        ),
    ]);
}

#[test]
fn an_untyped_empty_array_does_not_vote_on_the_common_supertype() {
    for sql in [
        "SELECT CASE WHEN true THEN [] ELSE [1.0] END AS x",
        "SELECT COALESCE([], [1.0]) AS x",
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("x := $query.x#1 [ARRAY<FLOAT64>]"),
            "{sql}: expected ARRAY<FLOAT64>, got\n{dump}"
        );
        assert!(
            dump.contains("Literal(Array([])) [ARRAY<FLOAT64>]"),
            "{sql}: expected the empty array to take the computed type, got\n{dump}"
        );
    }

    let dump = resolved("SELECT CASE WHEN true THEN [] ELSE NULL END AS x");
    assert!(
        dump.contains("x := $query.x#1 [ARRAY<INT64>]"),
        "expected ARRAY<INT64>, got\n{dump}"
    );

    assert_analysis_error(&[
        "SELECT Key FROM AllPseudoColumns UNION ALL SELECT [] FROM AllPseudoColumns",
    ]);
}

#[test]
fn struct_constructors_resolve_to_a_literal_or_a_make_struct() {
    assert!(
        resolved("SELECT STRUCT(x, label AS l) AS s FROM t")
            .contains("s := $query.s#3 [STRUCT<x INT64, l STRING>]")
    );
    assert!(
        resolved("SELECT STRUCT(1 AS a, 'x' AS b) AS s")
            .contains("Literal(Struct([Int64(1), String(\"x\")])) [STRUCT<a INT64, b STRING>]")
    );
    assert!(resolved("SELECT STRUCT() AS s").contains("Literal(Struct([])) [STRUCT<>]"));
    assert!(
        resolved("SELECT (1, NULL) AS s")
            .contains("MakeStruct(Literal(Int64(1)) [INT64], Literal(Null) [INT64])")
    );
    assert!(resolved("SELECT (1, CAST(NULL AS STRING)) AS s").contains(
        "MakeStruct(Literal(Int64(1)) [INT64], Literal(Null, has_explicit_type) [STRING]) [STRUCT<INT64, STRING>]"
    ));
    assert!(
        resolved("SELECT (CAST(NULL AS INT64), CAST(NULL AS STRING)) AS s")
            .contains("Literal(Struct([Null, Null]), has_explicit_type) [STRUCT<INT64, STRING>]")
    );
}
