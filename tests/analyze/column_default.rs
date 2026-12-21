use super::{assert_outcomes, assert_outcomes_with, catalog};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

#[test]
fn a_column_default_expression_sees_no_column_and_no_query() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
            (
                "CREATE TABLE t (a INT64, b INT64 DEFAULT a)",
                "Default value expressions cannot reference columns at [1:42]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT a)",
                "Default value expressions cannot reference columns at [1:33]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN Value SET DEFAULT KEy",
                "Default value expressions cannot reference columns at [1:53]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT nosuchname)",
                "Unrecognized name: nosuchname at [1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT (SELECT 1))",
                "A column default expression must not include a subquery at [1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT 1 + (SELECT 1))",
                "A column default expression must not include a subquery at [1:37]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT @p)",
                "Query parameters cannot be used inside a column default expression at [1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT SUM(1))",
                "Aggregate function SUM not allowed in a column default expression at [1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT SUM(1) OVER ())",
                "Analytic functions cannot be used inside a column default expression at [1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT 'x')",
                "Column default expression has type STRING which cannot be assigned to column \
                 type INT64 at [1:33]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN Value SET DEFAULT DATE '2020-01-01'",
                "Column default expression has type DATE which cannot be assigned to column \
                 type STRING at [1:53]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN nope SET DEFAULT 'x'",
                "Column not found: nope at [1:35]",
            ),
        ],
    );
}

fn unsupported_call(call: &str) -> String {
    format!(
        "Invalid default value expression for column a; Found unsupported function call '{call}'"
    )
}

#[test]
fn a_default_value_may_only_call_an_allowed_function() {
    // The sentence names the resolved call: a SAFE prefix and an alias drop out, an operator
    // answers with its symbol and a subscript with its bracket form.
    let refused = [
        ("INT64", "LENGTH('a')", "LENGTH"),
        ("INT64", "length('a')", "LENGTH"),
        ("INT64", "SAFE.LENGTH('a')", "LENGTH"),
        ("INT64", "CAST(SAFE.LENGTH('a') AS INT64)", "LENGTH"),
        ("INT64", "ABS(-1)", "ABS"),
        ("INT64", "IF(TRUE, 1, 2)", "IF"),
        ("INT64", "COALESCE(1, 2)", "COALESCE"),
        ("INT64", "IFNULL(1, 2)", "IFNULL"),
        ("INT64", "NULLIF(1, 2)", "NULLIF"),
        ("INT64", "CASE WHEN TRUE THEN 1 ELSE 2 END", "CASE"),
        ("INT64", "CASE 1 WHEN 1 THEN 1 ELSE 2 END", "CASE"),
        ("INT64", "1 + 2", "+"),
        ("INT64", "1 - 2", "-"),
        ("INT64", "-(1)", "-"),
        ("INT64", "- CAST(1 AS INT64)", "-"),
        ("INT64", "1 * 2", "*"),
        ("INT64", "~1", "~"),
        ("INT64", "1 & 2", "&"),
        ("INT64", "1 | 2", "|"),
        ("INT64", "1 ^ 2", "^"),
        ("INT64", "1 << 2", "<<"),
        ("INT64", "1 >> 2", ">>"),
        ("INT64", "[1, 2][OFFSET(0)]", "ARRAY[OFFSET()]"),
        ("INT64", "[1, 2][ORDINAL(1)]", "ARRAY[ORDINAL()]"),
        ("INT64", "[1, 2][SAFE_OFFSET(0)]", "ARRAY[SAFE_OFFSET()]"),
        ("INT64", "[1, 2][SAFE_ORDINAL(1)]", "ARRAY[SAFE_ORDINAL()]"),
        ("INT64", "EXTRACT(YEAR FROM DATE '2020-01-01')", "EXTRACT"),
        ("INT64", "ARRAY_LENGTH([1])", "ARRAY_LENGTH"),
        ("BOOL", "1 = 2", "="),
        ("BOOL", "1 != 2", "!="),
        ("BOOL", "1 < 2", "<"),
        ("BOOL", "1 IS NULL", "IS NULL"),
        ("BOOL", "1 IS NOT NULL", "NOT"),
        ("BOOL", "TRUE IS TRUE", "IS TRUE"),
        ("BOOL", "NOT TRUE", "NOT"),
        ("BOOL", "TRUE AND FALSE", "AND"),
        ("BOOL", "TRUE OR FALSE", "OR"),
        ("BOOL", "1 IN (1, 2)", "IN"),
        ("BOOL", "'a' IN UNNEST(['a'])", "IN UNNEST"),
        ("BOOL", "1 BETWEEN 0 AND 2", "BETWEEN"),
        ("BOOL", "'a' LIKE 'b'", "LIKE"),
        ("BOOL", "1 IS DISTINCT FROM 2", "IS DISTINCT FROM"),
        ("BOOL", "1 IS NOT DISTINCT FROM 2", "IS NOT DISTINCT FROM"),
        ("BOOL", "ARRAY_IS_DISTINCT([1.0])", "ARRAY_IS_DISTINCT"),
        ("BOOL", "SAFE.ARRAY_IS_DISTINCT([1.0])", "ARRAY_IS_DISTINCT"),
        ("FLOAT64", "-RAND()", "-"),
        ("FLOAT64", "1 / 2", "/"),
        ("FLOAT64", "IEEE_DIVIDE(1, 2)", "IEEE_DIVIDE"),
        ("STRING", "'a' || 'b'", "CONCAT"),
        ("STRING", "CONCAT('a', 'b')", "CONCAT"),
        ("STRING", "UPPER('a')", "UPPER"),
        ("STRING", "SUBSTR('abc', 1, 2)", "SUBSTR"),
        ("STRING", "SAFE.SUBSTR('abc', 1)", "SUBSTR"),
        ("STRING", "FORMAT('%d', 1)", "FORMAT"),
        ("STRING", "JSON_VALUE(JSON '{}', '$.a')", "JSON_VALUE"),
        ("STRING", "NET.HOST('a')", "NET.HOST"),
    ]
    .map(|(ty, default, call)| {
        (
            format!("CREATE TABLE t (a {ty} DEFAULT {default})"),
            unsupported_call(call),
        )
    });
    assert_outcomes(&refused.each_ref().map(|(sql, call)| (sql, call.as_str())));
}

#[test]
fn a_refused_default_names_its_outermost_refused_call() {
    // An allowed call or constructor is descended into; a refused call answers before its
    // arguments.
    let refused = [
        ("INT64", "LENGTH(UPPER('a'))", "LENGTH"),
        ("INT64", "ABS(LENGTH('a'))", "ABS"),
        (
            "INT64",
            "CAST(CAST(LENGTH('a') AS STRING) AS INT64)",
            "LENGTH",
        ),
        ("INT64", "CAST(UPPER('a') AS INT64) + LENGTH('a')", "+"),
        ("INT64", "COALESCE(LENGTH('a'), 1)", "COALESCE"),
        ("ARRAY<INT64>", "[LENGTH('a')]", "LENGTH"),
        (
            "ARRAY<STRUCT<x INT64>>",
            "[STRUCT(LENGTH('a') AS x)]",
            "LENGTH",
        ),
        (
            "STRUCT<x ARRAY<INT64>>",
            "STRUCT([LENGTH('a')] AS x)",
            "LENGTH",
        ),
        ("STRUCT<x INT64>", "STRUCT(LENGTH('a') AS x)", "LENGTH"),
    ]
    .map(|(ty, default, call)| {
        (
            format!("CREATE TABLE t (a {ty} DEFAULT {default})"),
            unsupported_call(call),
        )
    });
    assert_outcomes(&refused.each_ref().map(|(sql, call)| (sql, call.as_str())));
}
