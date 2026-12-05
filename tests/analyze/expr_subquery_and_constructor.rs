use super::{assert_service_replies, assert_unsupported, assert_upstream_replies, resolved};

#[test]
fn expression_subqueries_resolve_into_one_node_per_kind() {
    for (sql, node) in [
        ("SELECT (SELECT 1)", "SubqueryExpr(SCALAR) [INT64]"),
        ("SELECT EXISTS(SELECT 2)", "SubqueryExpr(EXISTS) [BOOL]"),
        (
            "SELECT ARRAY(SELECT 3)",
            "SubqueryExpr(ARRAY) [ARRAY<INT64>]",
        ),
        ("SELECT 1 IN (SELECT 4)", "SubqueryExpr(IN) [BOOL]"),
        ("SELECT 1 NOT IN (SELECT 4)", "$not(SubqueryExpr(IN) [BOOL]"),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(node), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn a_correlated_subquery_lists_the_columns_it_reads_from_outside() {
    assert!(!resolved("SELECT (SELECT Key FROM KeyValue) FROM t").contains("parameter_list"));

    let twice = resolved("SELECT (SELECT Key + Key) FROM KeyValue");
    assert_eq!(twice.matches("parameter_list: KeyValue.Key#1\n").count(), 1);

    // The inner subquery reads `kv.Key` two levels out, so its own list marks it correlated.
    let nested =
        resolved("SELECT (SELECT (SELECT a.x + kv.Key FROM t b) FROM t a) FROM KeyValue kv");
    assert_eq!(nested.matches("parameter_list:").count(), 2);
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1\n"),
        "{nested}"
    );
    assert!(
        nested.contains("parameter_list: KeyValue.Key#1 (correlated), t.x#3\n"),
        "{nested}"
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

// A subquery sees the post-grouping scope: an aggregate hoisted into a FROM-less subquery, a
// column and a field path the GROUP BY left behind, and a range variable, which is never visible
// after grouping.
#[test]
fn a_subquery_reads_the_post_grouping_scope() {
    assert_service_replies(&[
        (
            "SELECT (SELECT SUM(x)) FROM UNNEST([1,2]) AS x",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:16]",
        ),
        (
            "SELECT x, (SELECT y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) GROUP BY x",
            "SELECT without FROM clause expression references column y which is neither grouped \
             nor aggregated at [1:19]",
        ),
        (
            "SELECT t.x, (SELECT t.y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) AS t GROUP BY t.x",
            "SELECT without FROM clause expression references t.y which is neither grouped nor \
             aggregated at [1:21]",
        ),
        (
            "SELECT t.x, (SELECT AS STRUCT t.*) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) AS t \
             GROUP BY t.x",
            "SELECT without FROM clause expression references table alias t which is neither \
             grouped nor aggregated at [1:31]",
        ),
    ]);
}

#[test]
fn an_undeclared_query_parameter_is_refused_by_default() {
    assert_upstream_replies(&[
        ("SELECT @p", "ERROR: Query parameter 'p' not found [at 1:8]"),
        (
            "SELECT ?",
            "ERROR: Positional parameters are not supported [at 1:8]",
        ),
    ]);
}

// BigQuery appends a dump of the unpack's parse tree to the sentence; this analyzer does not.
#[test]
fn a_nested_unpack_is_refused_at_the_unpack() {
    assert_upstream_replies(&[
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
    ]);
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
fn typed_constructor_rejections() {
    assert_upstream_replies(&[
        (
            "SELECT ARRAY<INT64>['a']",
            "ERROR: Array element type STRING does not coerce to INT64 [at 1:21]",
        ),
        (
            "SELECT ARRAY<STRING>[b'abc']",
            "ERROR: Array element type BYTES does not coerce to STRING [at 1:22]",
        ),
        (
            "SELECT STRUCT<INT64>('a')",
            "ERROR: Struct field 1 has type STRING which does not coerce to INT64 [at 1:22]",
        ),
        (
            "SELECT STRUCT<INT64,STRING>(1)",
            "ERROR: STRUCT type has 2 fields but constructor call has 1 fields [at 1:8]",
        ),
        (
            "SELECT STRUCT<x INT64>(1 AS y)",
            "ERROR: STRUCT constructors cannot specify both an explicit type and field names \
             with AS [at 1:29]",
        ),
        (
            "SELECT ARRAY<ARRAY<INT64>>[]",
            "ERROR: Arrays of arrays are not supported [at 1:8]",
        ),
        (
            "SELECT ARRAY<INT64>[[1]]",
            "ERROR: Cannot construct array with element type ARRAY<INT64> because nested arrays \
             are not supported [at 1:21]",
        ),
        (
            "SELECT ARRAY<STRING(10)>['a']",
            "ERROR: Parameterized types are not supported in literal value construction \
             [at 1:20]",
        ),
        (
            "SELECT STRUCT<a STRING COLLATE 'und:ci'>('a')",
            "ERROR: Type with collation name is not supported in literal value construction \
             [at 1:24]",
        ),
        (
            "SELECT STRUCT<int64 int32>(1)",
            "ERROR: Type not found: int32; Did you mean to define the STRUCT field as `int32 \
             int64` instead?  [at 1:21]",
        ),
        (
            "SELECT STRUCT<a int32>(1)",
            "ERROR: Type not found: int32 [at 1:17]",
        ),
        (
            "SELECT ARRAY<STRUCT<a INT64>>[(1,2)]",
            "ERROR: Array element type STRUCT<INT64, INT64> does not coerce to STRUCT<a INT64> \
             [at 1:31]",
        ),
        (
            "SELECT ARRAY<INT64>[STRUCT(1 AS b)]",
            "ERROR: Array element type STRUCT<b INT64> does not coerce to INT64 [at 1:21]",
        ),
        (
            "SELECT STRUCT<a INT64>(STRUCT(1 AS b))",
            "ERROR: Struct field 1 has type STRUCT<b INT64> which does not coerce to INT64 \
             [at 1:24]",
        ),
        (
            "SELECT STRUCT<ARRAY<INT64>>(1)",
            "ERROR: Struct field 1 has type INT64 which does not coerce to ARRAY<INT64> [at 1:29]",
        ),
        (
            "SELECT STRUCT<ARRAY<INT64>>([1.5])",
            "ERROR: Struct field 1 has type ARRAY<FLOAT64> which does not coerce to ARRAY<INT64> \
             [at 1:29]",
        ),
        (
            "SELECT ARRAY<STRING>[(1+2)]",
            "ERROR: Array element type INT64 does not coerce to STRING [at 1:23]",
        ),
        (
            "SELECT STRUCT<a STRUCT<x INT64>>((1))",
            "ERROR: Struct field 1 has type INT64 which does not coerce to STRUCT<x INT64> \
             [at 1:35]",
        ),
        (
            "SELECT STRUCT<x ARRAY<STRING>>(ARRAY<INT64>[])",
            "ERROR: Struct field 1 has type ARRAY<INT64> which does not coerce to ARRAY<STRING> \
             [at 1:32]",
        ),
        (
            "SELECT ARRAY<DATE>[CAST('2020-01-01' AS STRING)]",
            "ERROR: Array element type STRING does not coerce to DATE [at 1:20]",
        ),
        (
            "SELECT ARRAY<NUMERIC>[CAST(1.5 AS FLOAT64)]",
            "ERROR: Array element type FLOAT64 does not coerce to NUMERIC [at 1:23]",
        ),
    ]);
}

#[test]
fn a_value_directed_coercion_reaches_nested_struct_fields() {
    for (sql, want) in [
        ("SELECT ARRAY<NUMERIC>[1.5]", "Array([Decimal(\"1.5\")])"),
        (
            "SELECT STRUCT<BIGNUMERIC>(1.5)",
            "Struct([Decimal(\"1.5\")])",
        ),
        (
            "SELECT STRUCT<x STRUCT<a NUMERIC>>(STRUCT(1.5 AS b))",
            "[STRUCT<x STRUCT<a NUMERIC>>]",
        ),
        (
            "SELECT ARRAY<STRUCT<a DATE>>[STRUCT('2020-01-01' AS b)]",
            "[ARRAY<STRUCT<a DATE>>]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(want), "for `{sql}`:\n{dump}");
    }
}

// A FLOAT64 literal takes the decimal side's type.
#[test]
fn a_literal_does_not_vote_on_the_candidate_supertype() {
    for (sql, want) in [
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
        ("SELECT IF(true, 1, 1.5)", "[FLOAT64]"),
        ("SELECT [1, 1.5]", "[ARRAY<FLOAT64>]"),
        ("SELECT 1 > 1.5", "[FLOAT64]"),
        ("SELECT COALESCE(CAST(1 AS NUMERIC), 2)", "[NUMERIC]"),
        ("SELECT CAST(1 AS NUMERIC) > 1", "$greater"),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(want), "for `{sql}`:\n{dump}");
    }
    assert_unsupported(&[
        "SELECT IF(true, CAST(NULL AS NUMERIC), 1e300)",
        "SELECT [CAST(NULL AS BIGNUMERIC), 1e300]",
    ]);
}

#[test]
fn a_third_operand_with_no_supertype_outranks_the_literal_coercion_failure() {
    assert_upstream_replies(&[
        (
            "SELECT ['a', true, DATE '2020-01-01']",
            "ERROR: Array elements of types {BOOL, STRING, DATE} do not have a common supertype \
             [at 1:8]",
        ),
        (
            "SELECT CASE WHEN true THEN 'a' WHEN false THEN true ELSE DATE '2020-01-01' END",
            "ERROR: No matching signature for operator CASE; all THEN/ELSE arguments must be \
             coercible to a common type but found: BOOL, DATE, STRING; actual argument types \
             (WHEN THEN) ELSE: (BOOL STRING) (BOOL BOOL) DATE [at 1:8]",
        ),
        (
            "SELECT DATE '2020-01-01' IN ('a', true)",
            "ERROR: No matching signature for operator IN for argument types DATE and \
             {BOOL, STRING} [at 1:26]",
        ),
        (
            "SELECT COALESCE('a', true, DATE '2020-01-01')",
            "ERROR: No matching signature for function COALESCE\n  \
             Argument types: STRING, BOOL, DATE\n  \
             Signature: COALESCE([T1, ...])\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {BOOL, STRING, DATE} [at 1:8]",
        ),
        (
            "SELECT DATE '2020-01-01' BETWEEN 'a' AND true",
            "ERROR: No matching signature for operator BETWEEN\n  \
             Argument types: DATE, STRING, BOOL\n  \
             Signature: (T1) BETWEEN (T1) AND (T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {BOOL, STRING, DATE} [at 1:26]",
        ),
    ]);
    // With a supertype to coerce to, the element's own conversion failure answers.
    assert_service_replies(&[(
        "SELECT ['a', DATE '2020-01-01']",
        r#"Could not cast literal "a" to type DATE at [1:9]"#,
    )]);
}

#[test]
fn a_templated_array_slot_infers_from_the_non_literal_member() {
    assert_upstream_replies(&[(
        "SELECT ARRAY_CONCAT([1.5], [CAST(1 AS NUMERIC)])",
        "ERROR: No matching signature for function ARRAY_CONCAT\n  \
         Argument types: ARRAY<FLOAT64>, ARRAY<NUMERIC>\n  \
         Signature: ARRAY_CONCAT(ARRAY<T1>, [ARRAY<T1>, ...])\n    \
         Unable to coerce type ARRAY<FLOAT64> to inferred array type ARRAY<NUMERIC> \
         for argument <array<T1>> [at 1:8]",
    )]);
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
            "for `{sql}`:\n{dump}"
        );
        assert!(
            dump.contains("Literal(Array([])) [ARRAY<FLOAT64>]"),
            "for `{sql}`:\n{dump}"
        );
    }

    let dump = resolved("SELECT CASE WHEN true THEN [] ELSE NULL END AS x");
    assert!(dump.contains("x := $query.x#1 [ARRAY<INT64>]"), "{dump}");

    assert_upstream_replies(&[(
        "SELECT Key FROM AllPseudoColumns UNION ALL SELECT [] FROM AllPseudoColumns",
        "ERROR: Could not cast literal [] to type INT32 [at 1:51]",
    )]);
}

#[test]
fn struct_constructors_resolve_to_a_literal_or_a_make_struct() {
    for (sql, want) in [
        (
            "SELECT STRUCT(x, label AS l) AS s FROM t",
            "s := $query.s#3 [STRUCT<x INT64, l STRING>]",
        ),
        (
            "SELECT STRUCT(1 AS a, 'x' AS b) AS s",
            "Literal(Struct([Int64(1), String(\"x\")])) [STRUCT<a INT64, b STRING>]",
        ),
        ("SELECT STRUCT() AS s", "Literal(Struct([])) [STRUCT<>]"),
        (
            "SELECT (1, NULL) AS s",
            "MakeStruct(Literal(Int64(1)) [INT64], Literal(Null) [INT64])",
        ),
        (
            "SELECT (1, CAST(NULL AS STRING)) AS s",
            "MakeStruct(Literal(Int64(1)) [INT64], Literal(Null, has_explicit_type) [STRING]) \
             [STRUCT<INT64, STRING>]",
        ),
        (
            "SELECT (CAST(NULL AS INT64), CAST(NULL AS STRING)) AS s",
            "Literal(Struct([Null, Null]), has_explicit_type) [STRUCT<INT64, STRING>]",
        ),
    ] {
        let dump = resolved(sql);
        assert!(dump.contains(want), "for `{sql}`:\n{dump}");
    }
}
