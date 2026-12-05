use super::{
    assert_service_replies_with_evidence, assert_upstream_replies_with_evidence, catalog, err,
    resolved,
};
use bigquerysql::analyze;

#[test]
fn type_parameters_on_a_column_are_validated_as_upstream_validates_them() {
    assert_upstream_replies_with_evidence(
        &[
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
        ],
        "each row is the live service's own statement and its own reply (dry run \
         2026-08-01); a value above INT64 is refused as a bad literal rather than with \
         upstream's `Integer type parameters must fall in the domain of INT64` — the \
         service does not reach resolver.cc:1904's UINT64 branch",
    );
}

#[test]
fn a_cast_targets_type_parameters_meet_the_validator_a_ddl_columns_do() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "each row is the live service's own statement and its own reply (dry run \
         2026-08-05); the CAST target runs the same validator a DDL column's type does \
         (`analyzer/type_parameters.rs`), it runs before the operand resolves — as \
         upstream's ResolveType/ResolveExpr order does at resolver_expr.cc:7318-7330, \
         which is why an unresolvable name loses to it — and it beats both the \
         unpositioned `Parameterized types are not allowed in CAST expressions.` and the \
         `COLLATE` refusal that follows it in ResolveSimpleType",
    );
}

#[test]
fn a_cast_target_type_parameter_the_resolved_tree_never_carries_is_accepted() {
    for sql in [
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
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "the live service accepts each of these (dry run 2026-08-05). Upstream's \
             ResolveExplicitCast has exactly three short-circuits that emit no ResolvedCast and \
             so discard the written type modifiers — an untyped NULL literal \
             (resolver_expr.cc:7351-7358), an untyped empty array with an array target \
             (:7360-7371) and an ERROR() call (function_resolver.cc:1488-1513) — and the \
             service's refusal reads the resolved tree, not the syntax. Neither STRING(MAX) nor \
             BIGNUMERIC(MAX) is refused here: the `Field 'x' has unsupported type parameter \
             MAX` rule is `post_resolver::column_walk`', it fires only on a declared column, and \
             a CAST puts no type parameters in the resolved tree for it to read. {sql}"
        );
    }
    assert_eq!(
        resolved("SELECT CAST(NULL AS NUMERIC(10, 2)) AS amount"),
        "\
QueryStmt
  output_columns:
    amount := $query.amount#1 [NUMERIC]
  ProjectScan [$query.amount#1]
    amount#1 := Literal(Null, has_explicit_type) [NUMERIC]
    SingleRowScan
",
        "dbt's contract probe (`cast(null as numeric(10, 2)) as amount`, \
         dbt/include/global_project/macros/adapters/columns.sql:63) resolves to a bare typed \
         NULL literal, which is what lets `smallquery-engine`'s lowering stay untouched"
    );
    assert_eq!(
        err("SELECT CAST([] AS STRING(10))").bigquery_string(),
        "Invalid cast from ARRAY<INT64> to STRING at [1:13]",
        "the empty-array short-circuit above is the only one of the three upstream gates on the \
         target: resolver_expr.cc:7361 takes it when `resolved_cast_type->IsArray()` and \
         otherwise falls through to CastResolutionError at :7368-7369, so a non-array target \
         never reaches the type-modifier question at all. The service answers this sentence \
         and leaves it \
         unchanged for `SELECT CAST([] AS STRING)` — the type parameters decide nothing here"
    );
}

#[test]
fn a_cast_target_type_parameter_that_reaches_the_resolved_tree_is_refused() {
    for sql in [
        "SELECT CAST('x' AS STRING(10))",
        "SELECT CAST(1 AS NUMERIC(5, 2))",
        "SELECT CAST(TRUE AS STRING(10))",
        "SELECT CAST(1+1 AS NUMERIC(10, 2))",
        "SELECT CAST(CURRENT_TIMESTAMP() AS STRING(10))",
        "SELECT CAST(x AS STRING(10)) FROM UNNEST(['a']) AS x",
        "SELECT SAFE_CAST('x' AS STRING(10))",
        "SELECT CAST(IF(TRUE, NULL, NULL) AS STRING(10))",
        "SELECT CAST(COALESCE(NULL, NULL) AS STRING(10))",
        "SELECT CAST(CAST(NULL AS INT64) AS NUMERIC(10, 2))",
        "SELECT CAST(CAST(NULL AS STRING) AS STRING(10))",
        "SELECT CAST(CAST(NULL AS STRING(10)) AS STRING(10))",
        "SELECT CAST(STRUCT('a') AS STRUCT<a STRING(10)>)",
        "SELECT CAST(STRUCT(NULL) AS STRUCT<a STRING(10)>)",
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            "Parameterized types are not allowed in CAST expressions.",
            "the service refuses every row with this unpositioned product restriction (dry run \
             2026-08-05), including the ones a fold turns into a NULL literal \
             (`IF(TRUE, NULL, NULL)`, `COALESCE(NULL, NULL)`) and the typed NULL a nested CAST \
             builds — so neither `literal`, nor `constant`, nor `folds to NULL` is the \
             predicate, and an undeclared parameter is deliberately not one of upstream's \
             short-circuits (function_resolver.cc:1548-1552 returns early only when the type \
             modifiers are empty). {sql}"
        );
    }
}
