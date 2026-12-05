use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
        .with_table(SimpleTable::new(
            "structured",
            vec![Column::new(
                "s",
                Type::Struct(
                    ["a b", "b", "c", "d"]
                        .into_iter()
                        .map(|name| StructField::named(name, Type::Int64))
                        .collect::<Vec<_>>()
                        .into(),
                ),
            )],
        ))
        .with_table(SimpleTable::new(
            "measured",
            vec![Column::new("v", Type::Float64)],
        ))
}

fn reject(sql: &str) -> (String, String) {
    super::rejection(sql, &catalog())
}

fn assert_message(sql: &str, want: &str) {
    assert_eq!(reject(sql).0, want, "{sql}");
}

fn assert_at(sql: &str, want: &str, at: &str) {
    let (message, position) = reject(sql);
    assert_eq!(message, want, "{sql}");
    assert_eq!(position, at, "{sql}");
}

#[test]
fn a_rejection_spells_the_type_it_blames_with_short_type_name() {
    for (sql, want, at) in [
        (
            "SELECT arr.* FROM (SELECT [STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)] AS arr)",
            "Dot-star is not supported for type ARRAY<STRUCT<a INT64, b INT64, c INT64, ...>>",
            "[at 1:8]",
        ),
        (
            "SELECT arr.* FROM (SELECT [STRUCT(1 AS `a b`)] AS arr)",
            "Dot-star is not supported for type ARRAY<STRUCT<`a b` INT64>>",
            "[at 1:8]",
        ),
        (
            "SELECT 1 FROM (SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) AS s) WHERE s",
            "WHERE clause should return type BOOL, but returns \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:74]",
        ),
        (
            "SELECT COUNT(*) FROM (SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) AS s) \
             GROUP BY s HAVING s",
            "HAVING clause should return type BOOL, but returns \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:93]",
        ),
        (
            "SELECT 1 FROM (SELECT 1 AS x) a \
             JOIN (SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) AS s) b ON b.s",
            "JOIN ON clause should return type BOOL, but returns \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:96]",
        ),
        (
            "SELECT 1 AS x FROM (SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) AS s) ORDER BY s",
            "ORDER BY does not support expressions of type \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:82]",
        ),
        (
            "SELECT [[STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)]]",
            "Cannot construct array with element type \
             ARRAY<STRUCT<a INT64, b INT64, c INT64, ...>> because nested arrays are not \
             supported",
            "[at 1:9]",
        ),
        (
            "SELECT ARRAY<INT64>[STRUCT(1 AS `a b`)]",
            "Array element type STRUCT<`a b` INT64> does not coerce to INT64",
            "[at 1:21]",
        ),
        (
            "SELECT ARRAY<STRUCT<a INT64, b INT64, c INT64, d INT64>>['x']",
            "Array element type STRING does not coerce to STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:58]",
        ),
        (
            "SELECT STRUCT<INT64>(STRUCT(1 AS a,2 AS b,3 AS c,4 AS d))",
            "Struct field 1 has type STRUCT<a INT64, b INT64, c INT64, ...> \
             which does not coerce to INT64",
            "[at 1:22]",
        ),
        (
            "SELECT STRUCT<STRUCT<a INT64, b INT64, c INT64, d INT64>>('x')",
            "Struct field 1 has type STRING which does not coerce to \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:59]",
        ),
        (
            "SELECT [STRUCT(1 AS a,2 AS b,3 AS c,4 AS d)][KEY(\"x\")]",
            "Only proto maps can be accessed using KEY or SAFE_KEY; tried to use map accessor on \
             ARRAY<STRUCT<a INT64, b INT64, c INT64, ...>>",
            "[at 1:46]",
        ),
        (
            "SELECT [1,2][OFFSET(STRUCT(1 AS a,2 AS b,3 AS c,4 AS d))]",
            "Array position in [] must be coercible to INT64 type, but has type \
             STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:21]",
        ),
        (
            "SELECT [1.0, 'a']",
            "Array elements of types {DOUBLE, STRING} do not have a common supertype",
            "[at 1:8]",
        ),
        (
            "SELECT [STRUCT(1 AS `a b`), 'x']",
            "Array elements of types {STRING, STRUCT<`a b` INT64>} do not have a common supertype",
            "[at 1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES([1.5], 'a')",
            "No matching signature for function ARRAY_INCLUDES\n  \
             Argument types: ARRAY<FLOAT64>, STRING\n  \
             Signature: ARRAY_INCLUDES(ARRAY<T1>, T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {DOUBLE, STRING}\n  \
             Signature: ARRAY_INCLUDES(ARRAY<T1>, FUNCTION<T1->BOOL>)\n    \
             Argument 2: expected FUNCTION<T1->BOOL>, found STRING",
            "[at 1:8]",
        ),
        (
            "SELECT 1.0 AS x UNION ALL SELECT \"a\"",
            "Column 1 in UNION ALL has incompatible types: DOUBLE, STRING",
            "[at 1:27]",
        ),
        (
            "SELECT STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d) AS x UNION ALL SELECT 1",
            "Column 1 in UNION ALL has incompatible types: \
             STRUCT<`a b` INT64, b INT64, c INT64, ...>, INT64",
            "[at 1:66]",
        ),
        (
            "SELECT EXTRACT(FOO FROM STRUCT(1 AS a,2 AS b,3 AS c,4 AS d))",
            "EXTRACT does not support arguments of type: STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:25]",
        ),
        (
            "SELECT EXTRACT(DATETIME FROM STRUCT(1 AS `a b`))",
            "EXTRACT from STRUCT<`a b` INT64> does not support the DATETIME date part",
            "[at 1:8]",
        ),
        (
            "SELECT s.zzz FROM (SELECT STRUCT(1 AS a,2 AS b,3 AS c,4 AS d) AS s)",
            "Field name zzz does not exist in STRUCT<a INT64, b INT64, c INT64, ...>",
            "[at 1:10]",
        ),
        (
            "SELECT ARRAY(SELECT [STRUCT(1 AS a,2 AS b,3 AS c,4 AS d)])",
            "Cannot use array subquery with column of type \
             ARRAY<STRUCT<a INT64, b INT64, c INT64, ...>> because nested arrays are not \
             supported",
            "[at 1:8]",
        ),
        (
            "SELECT CAST(STRUCT(1 AS `a b`) AS INT64)",
            "Invalid cast from STRUCT<`a b` INT64> to INT64",
            "[at 1:13]",
        ),
        (
            "CREATE TABLE t2 (c INT64) AS SELECT STRUCT(1 AS `a b`) AS c",
            "Column 'c' has type INT64 which cannot be coerced from query output type \
             STRUCT<`a b` INT64>",
            "[at 1:18]",
        ),
        (
            "UPDATE structured SET s[0] = 1 WHERE true",
            "UPDATE ... SET does not support value modification with [] for type \
             STRUCT<`a b` INT64, b INT64, c INT64, ...>",
            "[at 1:25]",
        ),
        (
            "UPDATE measured SET v[0] = 1 WHERE true",
            "UPDATE ... SET does not support value modification with [] for type FLOAT64",
            "[at 1:23]",
        ),
        (
            "SELECT * FROM (SELECT 1 AS x, STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) AS y) \
             PIVOT(SUM(x) FOR y IN (CONCAT('a','b') AS z))",
            "PIVOT IN list item must be type STRUCT<a INT64, b INT64, c INT64, ...> to match the \
             PIVOT FOR expression; found STRING",
            "[at 1:99]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN 'a' PRECEDING AND CURRENT ROW) FROM t",
            "Window framing expression for ROWS can only be of integer type, but has type STRING",
            "[at 1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x RANGE BETWEEN 'a' PRECEDING AND CURRENT ROW) FROM t",
            "Window framing expression has type STRING that cannot coerce to the type of the \
             ORDER BY expression, which is INT64",
            "[at 1:46]",
        ),
        (
            "MERGE INTO t USING (SELECT STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d) AS x FROM t) s \
             ON t.x = 1 WHEN NOT MATCHED THEN INSERT ROW",
            "Value has type STRUCT<`a b` INT64, b INT64, c INT64, ...> which cannot be inserted \
             into column x, which has type INT64",
            "[at 1:126]",
        ),
        (
            "MERGE INTO t USING (SELECT 1 AS a FROM t) s ON t.x = s.a \
             WHEN NOT MATCHED THEN INSERT (x) VALUES (STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d))",
            "Value has type STRUCT<`a b` INT64, b INT64, c INT64, ...> which cannot be inserted \
             into column x, which has type INT64",
            "[at 1:99]",
        ),
        (
            "SELECT WITH AGGREGATION_THRESHOLD \
             OPTIONS(threshold=STRUCT(1 AS a,2 AS b,3 AS c,4 AS d), privacy_unit_column=id) \
             COUNT(x) FROM (SELECT 1 AS id, 2 AS x)",
            "Aggregation threshold option threshold value has type \
             STRUCT<a INT64, b INT64, c INT64, ...> which cannot be coerced to expected type \
             INT64",
            "[at 1:53]",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY \
             OPTIONS(epsilon=[1.0], delta=1e-5, privacy_unit_column=id) \
             COUNT(x) FROM (SELECT 1 AS id, 2 AS x)",
            "Differential privacy option epsilon value has type ARRAY<FLOAT64> which cannot be \
             coerced to expected type FLOAT64",
            "[at 1:50]",
        ),
        (
            "SELECT WITH DIFFERENTIAL_PRIVACY \
             OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=id, \
                     group_selection_strategy=STRUCT(1 AS `a b`)) \
             COUNT(x) FROM (SELECT 1 AS id, 2 AS x)",
            "Differential privacy option group_selection_strategy value has type \
             STRUCT<`a b` INT64> which cannot be coerced to expected type \
             DIFFERENTIAL_PRIVACY_GROUP_SELECTION_STRATEGY",
            "[at 1:116]",
        ),
        (
            "SELECT CASE [STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)] \
             WHEN [STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)] THEN 1 END",
            "Argument 1 to CASE must support equality; Type \
             ARRAY<STRUCT<a INT64, b INT64, c INT64, ...>> does not",
            "[at 1:13]",
        ),
        (
            "SELECT CAST(NULL AS STRUCT<a INT64, b INT64, c INT64, d GEOGRAPHY>) UNION DISTINCT \
             SELECT CAST(NULL AS STRUCT<a INT64, b INT64, c INT64, d GEOGRAPHY>)",
            "Column 1 in UNION DISTINCT has type that does not support set operation \
             comparisons: STRUCT containing GEOGRAPHY",
            "[at 1:84]",
        ),
        (
            "SELECT CAST(NULL AS ARRAY<STRUCT<a INT64, b GEOGRAPHY>>) UNION DISTINCT \
             SELECT CAST(NULL AS ARRAY<STRUCT<a INT64, b GEOGRAPHY>>)",
            "Column 1 in UNION DISTINCT has type that does not support set operation \
             comparisons: ARRAY containing GEOGRAPHY",
            "[at 1:73]",
        ),
    ] {
        assert_at(sql, want, at);
    }

    for (sql, want) in [
        (
            "SELECT CAST(STRUCT(1 AS a,2 AS b,3 AS c,4 AS d) AS INT64)",
            "Invalid cast from STRUCT<a INT64, b INT64, c INT64, ...> to INT64",
        ),
        (
            "INSERT INTO t (x) VALUES (STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d))",
            "Value has type STRUCT<`a b` INT64, b INT64, c INT64, ...> which cannot be inserted \
             into column x, which has type INT64",
        ),
        (
            "INSERT INTO t (x) SELECT STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d)",
            "Query column 1 has type STRUCT<`a b` INT64, b INT64, c INT64, ...> which cannot be \
             inserted into column x, which has type INT64",
        ),
        (
            "UPDATE t SET x = STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d) WHERE true",
            "Value of type STRUCT<`a b` INT64, b INT64, c INT64, ...> cannot be assigned to x, \
             which has type INT64",
        ),
        (
            "DELETE FROM t WHERE STRUCT(1 AS `a b`, 2 AS b, 3 AS c, 4 AS d)",
            "WHERE clause should return type BOOL, but returns \
             STRUCT<`a b` INT64, b INT64, c INT64, ...>",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN NULL PRECEDING AND CURRENT ROW) FROM t",
            "Window framing expression cannot be NULL",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN ERROR('x') PRECEDING AND CURRENT ROW) \
             FROM t",
            "Window framing expression must be a literal or parameter",
        ),
    ] {
        assert_message(sql, want);
    }

    assert_message(
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN [] PRECEDING AND CURRENT ROW) FROM t",
        "Could not cast literal [] to type INT64",
    );
}

#[test]
fn type_name_is_the_whole_spelling_where_short_type_name_stops_at_three_fields() {
    let four = Type::Struct(
        ["a", "b", "c", "d"]
            .into_iter()
            .map(|name| StructField::named(name, Type::Int64))
            .collect::<Vec<_>>()
            .into(),
    );
    assert_eq!(
        four.type_name(),
        "STRUCT<a INT64, b INT64, c INT64, d INT64>",
        "the `, ...` elision belongs to ShortTypeName and to error messages alone"
    );
    assert_eq!(
        Type::Array(std::sync::Arc::new(four)).type_name(),
        "ARRAY<STRUCT<a INT64, b INT64, c INT64, d INT64>>",
        "ARRAY recurses with the same entry point rather than with the short one"
    );
    assert_eq!(
        Type::Struct(vec![StructField::named("a b", Type::Float64)].into()).type_name(),
        "STRUCT<`a b` FLOAT64>",
        "a field name that is not an identifier takes backticks, and DOUBLE is spelled FLOAT64 \
         because this crate is PRODUCT_EXTERNAL"
    );
    assert_eq!(
        Type::Struct(vec![StructField::unnamed(Type::Int64)].into()).type_name(),
        "STRUCT<INT64>",
        "an anonymous field contributes its type alone, with no leading space"
    );
}

#[test]
fn display_is_not_a_second_spelling_of_the_same_type() {
    let fields = Type::Struct(
        vec![
            StructField::named("select", Type::Int64),
            StructField::named("plain", Type::String),
            StructField::unnamed(Type::Float64),
        ]
        .into(),
    );
    for ty in [
        Type::Int64,
        Type::Float64,
        Type::Range(std::sync::Arc::new(Type::Date)),
        Type::Array(std::sync::Arc::new(fields.clone())),
        fields.clone(),
    ] {
        assert_eq!(
            ty.to_string(),
            ty.type_name(),
            "Display must delegate rather than compose a rival spelling"
        );
    }
    assert_eq!(
        fields.to_string(),
        "STRUCT<`select` INT64, plain STRING, FLOAT64>",
        "real_bigquery spells a reserved-word field name with backticks in \
         INFORMATION_SCHEMA.ROUTINES.data_type, so the renderer feeding that column may not \
         drop them"
    );
}

#[test]
fn struct_type_name_quotes_field_names_around_an_already_rendered_type() {
    assert_eq!(
        bigquerysql::types::struct_type_name([
            (Some("select"), "INT64 NOT NULL".to_string()),
            (Some("plain"), "STRING(5)".to_string()),
            (None, "FLOAT64".to_string()),
        ]),
        "STRUCT<`select` INT64 NOT NULL, plain STRING(5), FLOAT64>",
        "callers that decorate a field type with parameters or NOT NULL still share this \
         crate's quoting and joining"
    );
}
