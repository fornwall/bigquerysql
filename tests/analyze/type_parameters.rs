use super::{assert_resolves, assert_service_replies, assert_upstream_replies, resolved};

#[test]
fn column_type_parameters_are_validated() {
    // A value above INT64 is a bad literal, not upstream's out-of-domain type parameter.
    assert_upstream_replies(&[
        (
            "CREATE TABLE sq_scratch.tp12 (s STRING(0))",
            "ERROR: STRING length must be greater than 0 [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.q8 (s BYTES(0))",
            "ERROR: BYTES length must be greater than 0 [at 1:36]",
        ),
        (
            "CREATE TABLE sq_scratch.q3 (a ARRAY<STRING(0)>)",
            "ERROR: STRING length must be greater than 0 [at 1:43]",
        ),
        (
            "CREATE TABLE sq_scratch.s9 (s STRING('5'))",
            "ERROR: STRING length parameter must be an integer or MAX keyword [at 1:37]",
        ),
        (
            "CREATE TABLE sq_scratch.s10 (s STRING(5.0))",
            "ERROR: STRING length parameter must be an integer or MAX keyword [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.s11 (s STRING(TRUE))",
            "ERROR: STRING length parameter must be an integer or MAX keyword [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.s17 (s STRING(1e3))",
            "ERROR: STRING length parameter must be an integer or MAX keyword [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.s18 (s STRING(b'5'))",
            "ERROR: STRING length parameter must be an integer or MAX keyword [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.q13 (s STRING(5, 2))",
            "ERROR: STRING type can only have one parameter. Found 2 parameters [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.tp13 (n NUMERIC(0))",
            "ERROR: In NUMERIC(P), P must be between 1 and 29 [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.tp14 (n NUMERIC(40))",
            "ERROR: In NUMERIC(P), P must be between 1 and 29 [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.tp15 (n NUMERIC(5, 6))",
            "ERROR: In NUMERIC(P, 6), P must be between 6 and 35 [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.q5 (n NUMERIC(5, 10))",
            "ERROR: In NUMERIC(P, S), S must be between 0 and 9 [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.q14 (n NUMERIC(MAX))",
            "ERROR: NUMERIC precision must be an integer [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.q15 (n NUMERIC(5, MAX))",
            "ERROR: NUMERIC scale must be an integer [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.s14 (n NUMERIC(5, 2, 1))",
            "ERROR: NUMERIC type can only have 1 or 2 parameters. Found 3 parameters [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.q4 (a STRUCT<x NUMERIC(40)>)",
            "ERROR: In NUMERIC(P), P must be between 1 and 29 [at 1:47]",
        ),
        (
            "CREATE TABLE sq_scratch.q7 (n BIGNUMERIC(80))",
            "ERROR: In BIGNUMERIC(P), P must be between 1 and 38 [at 1:41]",
        ),
        (
            "CREATE TABLE sq_scratch.q6 (n BIGNUMERIC(5, 40))",
            "ERROR: In BIGNUMERIC(P, S), S must be between 0 and 38 [at 1:41]",
        ),
        (
            "CREATE TABLE sq_scratch.tp16 (n INT64(5))",
            "ERROR: INT64 does not support type parameters [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.q9 (d DATE(3))",
            "ERROR: DATE does not support type parameters [at 1:35]",
        ),
        (
            "CREATE TABLE sq_scratch.q10 (b BOOL(1))",
            "ERROR: BOOL does not support type parameters [at 1:36]",
        ),
        (
            "CREATE TABLE sq_scratch.q11 (f FLOAT64(5))",
            "ERROR: FLOAT64 does not support type parameters [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.q12 (j JSON(5))",
            "ERROR: JSON does not support type parameters [at 1:36]",
        ),
        (
            "CREATE TABLE sq_scratch.s2 (t DATETIME(3))",
            "ERROR: DATETIME does not support type parameters [at 1:39]",
        ),
        (
            "CREATE TABLE sq_scratch.s19 (g GEOGRAPHY(5))",
            "ERROR: GEOGRAPHY does not support type parameters [at 1:41]",
        ),
        (
            "CREATE TABLE sq_scratch.s20 (i INTERVAL(5))",
            "ERROR: INTERVAL does not support type parameters [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.q16 (a ARRAY<INT64(5)>)",
            "ERROR: INT64 does not support type parameters [at 1:43]",
        ),
        (
            "CREATE TABLE sq_scratch.t1 (t TIMESTAMP(4))",
            "ERROR: TIMESTAMP precision must be 0, 3, 6, 9, or 12 [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.t2 (t TIMESTAMP(3, 4))",
            "ERROR: TIMESTAMP type can only have one parameter. Found 2 parameters [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.s1 (t TIMESTAMP(3))",
            "ERROR: Timestamp precision type parameter is not supported [at 1:40]",
        ),
        (
            "CREATE TABLE sq_scratch.s3 (a ARRAY<INT64>(5))",
            "ERROR: ARRAY<INT64> type cannot have type parameters by itself, it can only have \
                 type parameters on its element type [at 1:43]",
        ),
        (
            "CREATE TABLE sq_scratch.s4 (a STRUCT<x INT64>(5))",
            "ERROR: STRUCT<x INT64> type cannot have type parameters by itself, it can only have \
                 type parameters on its struct fields [at 1:46]",
        ),
        (
            "CREATE TABLE sq_scratch.t5 (a STRUCT<x INT64, y INT64, z INT64, w INT64>(5))",
            "ERROR: STRUCT<x INT64, y INT64, z INT64, ...> type cannot have type parameters by \
                 itself, it can only have type parameters on its struct fields [at 1:73]",
        ),
        (
            "CREATE TABLE sq_scratch.t4 (s STRING(9223372036854775808))",
            "ERROR: Invalid integer literal: 9223372036854775808 [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.t3 (s STRING(10000000000000000000))",
            "ERROR: Invalid integer literal: 10000000000000000000 [at 1:38]",
        ),
        (
            "CREATE TABLE sq_scratch.s13 (s STRING(99999999999999999999999))",
            "ERROR: Invalid integer literal: 99999999999999999999999 [at 1:39]",
        ),
    ]);
}

#[test]
fn cast_target_type_parameters_are_validated_first() {
    // The target is validated before the operand resolves, and before both the unpositioned
    // refusal of a parameterized CAST and the COLLATE refusal.
    assert_service_replies(&[
        (
            "SELECT CAST(NULL AS INT64(10))",
            "INT64 does not support type parameters at [1:26]",
        ),
        (
            "SELECT CAST(NULL AS DATE(3))",
            "DATE does not support type parameters at [1:25]",
        ),
        (
            "SELECT CAST(NULL AS TIMESTAMP(3))",
            "Timestamp precision type parameter is not supported at [1:30]",
        ),
        (
            "SELECT CAST(NULL AS STRING(0))",
            "STRING length must be greater than 0 at [1:27]",
        ),
        (
            "SELECT CAST(NULL AS STRING('5'))",
            "STRING length parameter must be an integer or MAX keyword at [1:27]",
        ),
        (
            "SELECT CAST(NULL AS NUMERIC(1, 2))",
            "In NUMERIC(P, 2), P must be between 2 and 31 at [1:28]",
        ),
        (
            "SELECT CAST(NULL AS NUMERIC(100, 2))",
            "In NUMERIC(P, 2), P must be between 2 and 31 at [1:28]",
        ),
        (
            "SELECT CAST(NULL AS NUMERIC(5, 2, 1))",
            "NUMERIC type can only have 1 or 2 parameters. Found 3 parameters at [1:28]",
        ),
        (
            "SELECT CAST(NULL AS ARRAY<STRING(0)>)",
            "STRING length must be greater than 0 at [1:33]",
        ),
        (
            "SELECT CAST(NULL AS STRUCT<a STRING(0)>)",
            "STRING length must be greater than 0 at [1:36]",
        ),
        (
            "SELECT CAST([] AS ARRAY<STRING(0)>)",
            "STRING length must be greater than 0 at [1:31]",
        ),
        (
            "SELECT CAST(ERROR('x') AS STRING(0))",
            "STRING length must be greater than 0 at [1:33]",
        ),
        (
            "SELECT CAST(NULL AS ARRAY<INT64>(5))",
            "ARRAY<INT64> type cannot have type parameters by itself, it can only have type \
                 parameters on its element type at [1:33]",
        ),
        (
            "SELECT CAST(NULL AS STRUCT<a INT64>(5))",
            "STRUCT<a INT64> type cannot have type parameters by itself, it can only have type \
                 parameters on its struct fields at [1:36]",
        ),
        (
            "SELECT CAST(nosuchcol AS STRING(0))",
            "STRING length must be greater than 0 at [1:32]",
        ),
        (
            "SELECT CAST(nosuchcol AS INT64(5))",
            "INT64 does not support type parameters at [1:31]",
        ),
        (
            "SELECT CAST('x' AS STRING(0))",
            "STRING length must be greater than 0 at [1:26]",
        ),
        (
            "SELECT CAST('x' AS INT64(5))",
            "INT64 does not support type parameters at [1:25]",
        ),
        (
            "SELECT CAST('x' AS DATE(3))",
            "DATE does not support type parameters at [1:24]",
        ),
        (
            "SELECT CAST(NULL AS STRING(0) COLLATE 'und:ci')",
            "STRING length must be greater than 0 at [1:27]",
        ),
        (
            "SELECT CAST('a' AS STRING(0) COLLATE 'und:ci')",
            "STRING length must be greater than 0 at [1:26]",
        ),
    ]);
}

#[test]
fn cast_type_parameters_absent_from_the_tree_are_accepted() {
    // An untyped NULL, an untyped empty array cast to an array, and ERROR() emit no Cast, so their
    // type parameters never reach the tree the refusal reads.
    assert_resolves(&[
        "SELECT CAST(NULL AS NUMERIC(10, 2)) AS amount",
        "SELECT CAST(NULL AS STRING(10)) AS s",
        "SELECT CAST(NULL AS STRING(MAX))",
        "SELECT CAST(NULL AS BYTES(10))",
        "SELECT CAST(NULL AS BIGNUMERIC(10, 2))",
        "SELECT CAST(NULL AS BIGNUMERIC(MAX))",
        "SELECT CAST(NULL AS ARRAY<STRING(10)>)",
        "SELECT CAST(NULL AS STRUCT<a STRING(10)>)",
        "SELECT SAFE_CAST(NULL AS NUMERIC(10, 2))",
        "SELECT CAST((NULL) AS STRING(10))",
        "SELECT CAST(NULL AS NUMERIC(10, 2)) + 1",
        "SELECT CAST(NULL AS STRING(10)) = 'a'",
        "SELECT CONCAT(CAST(NULL AS STRING(10)), 'a')",
        "SELECT CAST(NULL AS STRING(10)) FROM UNNEST([1, 2]) AS x",
        "SELECT CAST([] AS ARRAY<STRING(10)>)",
        "SELECT CAST(ERROR('x') AS STRING(10))",
    ]);
    // dbt's contract probe resolves to a bare typed NULL literal.
    assert_eq!(
        resolved("SELECT CAST(NULL AS NUMERIC(10, 2)) AS amount"),
        "\
QueryStmt
  output_columns:
    amount := $query.amount#1 [NUMERIC]
  ProjectScan [$query.amount#1]
    amount#1 := Literal(Null, has_explicit_type) [NUMERIC]
    SingleRowScan
"
    );
    // The empty-array short-circuit needs an array target; otherwise the cast itself fails.
    assert_service_replies(&[(
        "SELECT CAST([] AS STRING(10))",
        "Invalid cast from ARRAY<INT64> to STRING at [1:13]",
    )]);
}

#[test]
fn cast_type_parameters_that_reach_the_tree_are_refused() {
    // Expressions that fold to NULL and typed NULLs from a nested CAST still count.
    let refusal = "Parameterized types are not allowed in CAST expressions.";
    assert_service_replies(&[
        ("SELECT CAST('x' AS STRING(10))", refusal),
        ("SELECT CAST(1 AS NUMERIC(5, 2))", refusal),
        ("SELECT CAST(TRUE AS STRING(10))", refusal),
        ("SELECT CAST(1+1 AS NUMERIC(10, 2))", refusal),
        ("SELECT CAST(CURRENT_TIMESTAMP() AS STRING(10))", refusal),
        (
            "SELECT CAST(x AS STRING(10)) FROM UNNEST(['a']) AS x",
            refusal,
        ),
        ("SELECT SAFE_CAST('x' AS STRING(10))", refusal),
        ("SELECT CAST(IF(TRUE, NULL, NULL) AS STRING(10))", refusal),
        ("SELECT CAST(COALESCE(NULL, NULL) AS STRING(10))", refusal),
        (
            "SELECT CAST(CAST(NULL AS INT64) AS NUMERIC(10, 2))",
            refusal,
        ),
        ("SELECT CAST(CAST(NULL AS STRING) AS STRING(10))", refusal),
        (
            "SELECT CAST(CAST(NULL AS STRING(10)) AS STRING(10))",
            refusal,
        ),
        ("SELECT CAST(STRUCT('a') AS STRUCT<a STRING(10)>)", refusal),
        ("SELECT CAST(STRUCT(NULL) AS STRUCT<a STRING(10)>)", refusal),
    ]);
}
