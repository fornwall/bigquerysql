use super::{
    assert_messages, assert_replies_with, assert_resolves, assert_upstream_replies, catalog,
};
use bigquerysql::{AnalyzeOptions, Error, QueryParameters, Type};

#[test]
fn a_column_default_expression_sees_no_column_and_no_query() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_replies_with(
        &catalog(),
        &options,
        &[
            (
                "CREATE TABLE t (a INT64, b INT64 DEFAULT a)",
                "ERROR: Default value expressions cannot reference columns [at 1:42]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT a)",
                "ERROR: Default value expressions cannot reference columns [at 1:33]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN Value SET DEFAULT KEy",
                "ERROR: Default value expressions cannot reference columns [at 1:53]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT nosuchname)",
                "ERROR: Unrecognized name: nosuchname [at 1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT (SELECT 1))",
                "ERROR: A column default expression must not include a subquery [at 1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT 1 + (SELECT 1))",
                "ERROR: A column default expression must not include a subquery [at 1:37]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT @p)",
                "ERROR: Query parameters cannot be used inside a column default expression [at 1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT SUM(1))",
                "ERROR: Aggregate function SUM not allowed in a column default expression [at 1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT SUM(1) OVER ())",
                "ERROR: Analytic functions cannot be used inside a column default expression \
                 [at 1:33]",
            ),
            (
                "CREATE TABLE t (a INT64 DEFAULT 'x')",
                "ERROR: Column default expression has type STRING which cannot be assigned to column \
                 type INT64 [at 1:33]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN Value SET DEFAULT DATE '2020-01-01'",
                "ERROR: Column default expression has type DATE which cannot be assigned to column \
                 type STRING [at 1:53]",
            ),
            (
                "ALTER TABLE KeyValue ALTER COLUMN nope SET DEFAULT 'x'",
                "ERROR: Column not found: nope [at 1:35]",
            ),
        ],
        Error::upstream_string,
    );
}

#[test]
fn column_definitions_resolve_plain_then_defaulted_then_generated() {
    // The written list is walked once for repeated names; each row would answer for another
    // column under another order.
    assert_upstream_replies(&[
        (
            "CREATE TABLE t (a INT64, b UNKNOWNTYPE, a INT64)",
            "ERROR: Type not found: UNKNOWNTYPE [at 1:28]",
        ),
        (
            "CREATE TABLE t (a UNKNOWNTYPE, b INT64, b INT64)",
            "ERROR: Type not found: UNKNOWNTYPE [at 1:19]",
        ),
        (
            "CREATE TABLE t (a INT64 AS (1), b UNKNOWNTYPE)",
            "ERROR: Type not found: UNKNOWNTYPE [at 1:35]",
        ),
        (
            "CREATE TABLE t (a INT64 AS (1), b INT64 DEFAULT 'x')",
            "ERROR: Column default expression has type STRING which cannot be assigned to column \
             type INT64 [at 1:49]",
        ),
        (
            "CREATE TABLE t (a INT64 DEFAULT 'x', b INT64 AS (1))",
            "ERROR: Column default expression has type STRING which cannot be assigned to column \
             type INT64 [at 1:33]",
        ),
    ]);
}

#[test]
fn an_added_columns_default_sees_no_column_dropped_earlier() {
    // A name dropped earlier in the statement stays unknown even where a later ADD COLUMN puts
    // it back.
    assert_upstream_replies(&[
        (
            "ALTER TABLE KeyValue DROP COLUMN key, ADD COLUMN foo STRING DEFAULT Key",
            "ERROR: Unrecognized name: Key [at 1:69]",
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN key, ADD COLUMN key STRING, \
             ADD COLUMN z STRING DEFAULT key",
            "ERROR: Unrecognized name: key [at 1:90]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS key STRING DEFAULT key",
            "ERROR: Default value expressions cannot reference columns [at 1:66]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN foo INT64, ADD COLUMN bar INT64 DEFAULT foo + 100",
            "ERROR: Default value expressions cannot reference columns [at 1:73]",
        ),
    ]);
}

fn unsupported_call(call: &str) -> String {
    format!(
        "Invalid default value expression for column a; Found unsupported function call '{call}'"
    )
}

#[test]
fn a_default_value_may_only_call_an_allowed_function() {
    assert_resolves(&[
        "CREATE TABLE t (a INT64 DEFAULT 1)",
        "CREATE TABLE t (a INT64 DEFAULT NULL)",
        "CREATE TABLE t (a INT64 DEFAULT -1)",
        "CREATE TABLE t (a INT64 DEFAULT (1))",
        "CREATE TABLE t (a INT64 DEFAULT CAST('1' AS INT64))",
        "CREATE TABLE t (a INT64 DEFAULT SAFE_CAST('1' AS INT64))",
        "CREATE TABLE t (a STRING DEFAULT CAST(RAND() AS STRING))",
        "CREATE TABLE t (a STRING DEFAULT SAFE_CAST(RAND() AS STRING))",
        "CREATE TABLE t (a ARRAY<INT64> DEFAULT [1, 2])",
        "CREATE TABLE t (a ARRAY<INT64> DEFAULT ARRAY<INT64>[1])",
        "CREATE TABLE t (a ARRAY<FLOAT64> DEFAULT [RAND()])",
        "CREATE TABLE t (a STRUCT<x INT64> DEFAULT STRUCT(1 AS x))",
        "CREATE TABLE t (a STRUCT<x FLOAT64> DEFAULT STRUCT(RAND() AS x))",
        "CREATE TABLE t (a STRUCT<x INT64, y INT64> DEFAULT (1, 2))",
        "CREATE TABLE t (a INT64 DEFAULT STRUCT(1 AS x).x)",
        "CREATE TABLE t (a TIMESTAMP DEFAULT CURRENT_TIMESTAMP())",
        "CREATE TABLE t (a TIMESTAMP DEFAULT CURRENT_TIMESTAMP)",
        "CREATE TABLE t (a DATE DEFAULT CURRENT_DATE())",
        "CREATE TABLE t (a DATE DEFAULT CURRENT_DATE('UTC'))",
        "CREATE TABLE t (a DATETIME DEFAULT CURRENT_DATETIME())",
        "CREATE TABLE t (a TIME DEFAULT CURRENT_TIME())",
        "CREATE TABLE t (a STRING DEFAULT SESSION_USER())",
        "CREATE TABLE t (a STRING DEFAULT GENERATE_UUID())",
        "CREATE TABLE t (a FLOAT64 DEFAULT RAND())",
        "CREATE TABLE t (a FLOAT64 DEFAULT SAFE.RAND())",
        "CREATE TABLE t (a STRING DEFAULT SAFE.GENERATE_UUID())",
        "CREATE TABLE t (a DATE DEFAULT DATE '2020-01-01')",
        "CREATE TABLE t (a NUMERIC DEFAULT NUMERIC '1')",
        "CREATE TABLE t (a INTERVAL DEFAULT INTERVAL '1' DAY)",
        "CREATE TABLE t (a JSON DEFAULT JSON '{\"a\":1}')",
        "CREATE TABLE t (a JSON DEFAULT JSON '{\"a\":1}'.a)",
        "CREATE TABLE t (a STRING DEFAULT CAST(CURRENT_DATE() AS STRING))",
    ]);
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
    assert_messages(&refused.each_ref().map(|(sql, call)| (sql, call.as_str())));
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
    assert_messages(&refused.each_ref().map(|(sql, call)| (sql, call.as_str())));
}
