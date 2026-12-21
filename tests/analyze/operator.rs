use super::{assert_cases, catalog, resolved, tree, tree_with};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

fn error(sql: &str) -> String {
    tree(&catalog(), sql).unwrap_err().to_string()
}

#[test]
fn both_not_equal_spellings_lower_to_the_same_builtin() {
    assert_eq!(
        resolved("SELECT x <> 0 AS d FROM t"),
        resolved("SELECT x != 0 AS d FROM t"),
    );
}

#[test]
fn a_logical_chain_is_one_variadic_call() {
    let long = format!("SELECT {} AS c", vec!["true"; 500].join(" AND "));
    assert!(resolved(&long).contains("c := $query.c#1 [BOOL]"));
}

#[test]
fn safe_prefix_becomes_an_error_mode_on_the_call() {
    assert_eq!(
        resolved("SELECT saFE.SUBSTR(label, 1) AS n FROM t"),
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
    );
}

#[test]
fn arithmetic_mismatches_list_every_overload() {
    let divide = tree(&catalog(), "SELECT 'a' / true")
        .unwrap_err()
        .message()
        .to_string();
    assert!(
        divide.starts_with(
            "No matching signature for operator /\n  \
             Argument types: STRING, BOOL\n  \
             Signature: FLOAT64 / FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64"
        ),
        "{divide}"
    );
}

#[test]
fn a_cast_string_operand_lists_overloads_instead_of_folding() {
    let plus = error("SELECT CAST('2020-01-01' AS STRING) + 1");
    let minus = error("SELECT CAST('2020-01-01' AS STRING) - 1");
    for (reply, head) in [
        (
            &plus,
            "No matching signature for operator +\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 + INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64",
        ),
        (
            &minus,
            "No matching signature for operator -\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 - INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: NUMERIC - NUMERIC",
        ),
    ] {
        assert!(
            reply.starts_with(head) && reply.ends_with(" at [1:8]"),
            "{reply}"
        );
    }
    assert_eq!(error("SELECT CAST(NULL AS STRING) + 1"), plus);
    assert_eq!(
        error("SELECT CAST('2020-01-02' AS STRING) - CAST('2020-01-01' AS STRING)"),
        minus.replace("types: STRING, INT64", "types: STRING, STRING"),
    );
}

#[test]
fn timestamp_from_unix_functions_are_not_implemented() {
    for name in [
        "TIMESTAMP_FROM_UNIX_SECONDS",
        "TIMESTAMP_FROM_UNIX_MILLIS",
        "TIMESTAMP_FROM_UNIX_MICROS",
    ] {
        let cases = r#"
        SELECT NAME(1)
          Function NAME is not yet implemented
        SELECT NAME()
          Function NAME is not yet implemented
        SELECT NAME(1, 2)
          Function NAME is not yet implemented
        SELECT NAME('x')
          Function NAME is not yet implemented
        SELECT NAME(nosuchcolumn)
          Function NAME is not yet implemented
        SELECT NAME(nosuchfunction(1))
          Function NAME is not yet implemented
        SELECT SAFE.NAME(1)
          Function NAME is not yet implemented
        SELECT NAME(DISTINCT 1)
          Function NAME is not yet implemented
        SELECT NAME(1) OVER () FROM UNNEST([1]) AS x
          Function NAME is not yet implemented
        SELECT NAME(1), 1 + 'a'
          Function NAME is not yet implemented
        CREATE VIEW v2 AS SELECT NAME(1) AS a
          Function NAME is not yet implemented
        SELECT 1 + 'a', NAME(1)
          Could not cast literal "a" to type DATE at [1:12]
        SELECT nosuchcolumn, NAME(1)
          Unrecognized name: nosuchcolumn at [1:8]
        "#;
        assert_cases(|sql| tree(&catalog(), sql), &cases.replace("NAME", name));
    }
}

#[test]
fn concat_rejections_name_the_failing_slot() {
    let supertype = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                     Unable to find common supertype for templated argument <T1>\n      \
                     Input types for <T1>: {INT64, STRING}";
    let inferred = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                    Unable to coerce type ARRAY<INT64> to inferred array type \
                    ARRAY<FLOAT64> for argument <array<T1>>";
    for (sql, array_mismatch, first) in [
        ("SELECT [1] || ['a']", supertype, "ARRAY<INT64>"),
        ("SELECT ['a'] || [1]", supertype, "ARRAY<STRING>"),
        ("SELECT [1] || [1.5]", inferred, "ARRAY<INT64>"),
        ("SELECT [1.5] || [1]", inferred, "ARRAY<FLOAT64>"),
        (
            "SELECT [x] || [y] FROM (SELECT 1 AS x, 2.5 AS y)",
            inferred,
            "ARRAY<INT64>",
        ),
        (
            "SELECT [x] || [y] FROM (SELECT 'a' AS x, b'b' AS y)",
            "Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRING, BYTES}",
            "ARRAY<STRING>",
        ),
        (
            "SELECT [1] || [2] || 'a'",
            "Argument 3: expected array type but found STRING",
            "ARRAY<INT64>",
        ),
        (
            "SELECT STRUCT(1 AS a) || 'b'",
            "Argument 1: expected array type but found STRUCT<a INT64>",
            "STRUCT<a INT64>",
        ),
        (
            "SELECT JSON '1' || 'b'",
            "Argument 1: expected array type but found JSON",
            "JSON",
        ),
    ] {
        let tail = format!(
            "{array_mismatch}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    \
             Argument 1: expected GRAPH_PATH, found {first}"
        );
        let got = tree(&catalog(), sql).unwrap_err().message().to_string();
        assert!(got.ends_with(&tail), "for `{sql}`: {got}");
    }
    for (sql, part) in [
        (
            "SELECT 'a' || 'b' || b'c'",
            "Argument 3: Unable to coerce type BYTES to expected type STRING",
        ),
        (
            "SELECT NULL || b'a' || 'c'",
            "No matching signature for operator ||\n  Argument types: NULL, BYTES, STRING",
        ),
        (
            "SELECT ['a'] || [] || [1]",
            "Argument types: ARRAY<STRING>, [], ARRAY<INT64>",
        ),
    ] {
        let got = tree(&catalog(), sql).unwrap_err().message().to_string();
        assert!(got.contains(part), "for `{sql}`: {got}");
    }
}

#[test]
fn diagnostic_type_sets_keep_literals_and_parameters_apart() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for (sql, tail) in [
        (
            "SELECT COALESCE(@p, x, 1) FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:8]",
        ),
        (
            "SELECT 1 BETWEEN @p AND x FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:10]",
        ),
        (
            "SELECT [@p] || [x] || [1] FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, \
             ...])\n    Argument 1: expected GRAPH_PATH, found ARRAY<STRING> [at 1:8]",
        ),
    ] {
        let got = tree_with(&catalog(), &options, sql)
            .unwrap_err()
            .upstream_string();
        assert!(got.ends_with(tail), "for `{sql}`: {got}");
    }
}

#[test]
fn literal_null_operands_are_refused_after_the_call_resolves() {
    // An operand no overload accepts fails the call before the literal NULL is examined.
    for (sql, head) in [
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
        (
            "SELECT CAST(NULL AS INT64) + b'a'",
            "No matching signature for operator +\n  Argument types: INT64, BYTES",
        ),
        (
            "SELECT 1 NOT LIKE NULL",
            "No matching signature for operator LIKE for argument types: INT64, NULL",
        ),
    ] {
        let got = tree(&catalog(), sql).unwrap_err().message().to_string();
        assert!(got.starts_with(head), "for `{sql}`: {got}");
    }
}

#[test]
fn is_true_and_is_false_list_their_bool_signature() {
    let listing = |op: &str, ty: &str| {
        format!(
            "No matching signature for operator {op}\n  \
             Argument types: {ty}\n  \
             Signature: (BOOL) {op}\n    \
             Argument 1: Unable to coerce type {ty} to expected type BOOL at [1:8]"
        )
    };
    for (sql, ty) in [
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
        ("SELECT 1 IS NOT TRUE", "INT64"),
    ] {
        assert_eq!(error(sql), listing("IS TRUE", ty));
    }
    for sql in ["SELECT 1 IS FALSE", "SELECT 1 IS NOT FALSE"] {
        assert_eq!(error(sql), listing("IS FALSE", "INT64"));
    }
}

#[test]
fn is_distinct_from_lists_its_templated_signature() {
    let listing = |name: &str, args: &str, set: &str| {
        format!(
            "No matching signature for operator {name}\n  \
             Argument types: {args}\n  \
             Signature: T1 {name} T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {set} at [1:8]"
        )
    };
    for (sql, args, set) in [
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
        (
            "SELECT [1] IS DISTINCT FROM ['a']",
            "ARRAY<INT64>, ARRAY<STRING>",
            "{ARRAY<INT64>, ARRAY<STRING>}",
        ),
        (
            "SELECT CAST(NULL AS GEOGRAPHY) IS DISTINCT FROM 'a'",
            "GEOGRAPHY, STRING",
            "{STRING, GEOGRAPHY}",
        ),
    ] {
        assert_eq!(error(sql), listing("IS DISTINCT FROM", args, set));
        let negated = sql.replace(" IS DISTINCT FROM ", " IS NOT DISTINCT FROM ");
        assert_eq!(error(&negated), listing("IS NOT DISTINCT FROM", args, set));
    }
    assert_eq!(
        error("SELECT [1] IS NOT DISTINCT FROM [1.5]"),
        listing(
            "IS NOT DISTINCT FROM",
            "ARRAY<INT64>, ARRAY<FLOAT64>",
            "{ARRAY<DOUBLE>, ARRAY<INT64>}",
        )
    );
}
