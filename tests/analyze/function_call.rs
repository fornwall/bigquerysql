use super::{
    ACCEPTED_OUTRIGHT, assert_analysis_error, assert_messages, assert_replies_against,
    assert_resolves, assert_service_replies, assert_upstream_replies, err, resolved,
};
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::{AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Type};

#[track_caller]
fn assert_trees_contain(cases: &[(&str, &str)]) {
    for (sql, fragment) in cases {
        let tree = resolved(sql);
        assert!(tree.contains(fragment), "for `{sql}`:\n{tree}");
    }
}

#[test]
fn overloads_are_chosen_by_argument_type() {
    assert_trees_contain(&[
        (
            "SELECT ABS(x) AS a FROM t",
            "abs(ColumnRef(t.x#1) [INT64]) [INT64]",
        ),
        (
            "SELECT ABS(2.5) AS a",
            "abs(Literal(Float64(2.5)) [FLOAT64]) [FLOAT64]",
        ),
        (
            "SELECT STARTS_WITH(label, 'a') AS b FROM t",
            "starts_with(ColumnRef(t.label#2) [STRING], Literal(String(\"a\")) [STRING]) [BOOL]",
        ),
        (
            "SELECT lower(label) FROM t",
            "lower(ColumnRef(t.label#2) [STRING]) [STRING]",
        ),
        (
            "SELECT SUBSTRING(label, 1) FROM t",
            "substr(ColumnRef(t.label#2) [STRING], Literal(Int64(1)) [INT64]) [STRING]",
        ),
        (
            "SELECT IFNULL(x, 2.5) AS n FROM t",
            "ifnull(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) \
             [FLOAT64]",
        ),
        (
            "SELECT COALESCE(label, 'z') AS c FROM t",
            "coalesce(ColumnRef(t.label#2) [STRING], Literal(String(\"z\")) [STRING]) [STRING]",
        ),
        (
            r#"SELECT CONCAT(b"a", b"b") AS c"#,
            "concat(Literal(Bytes([97])) [BYTES], Literal(Bytes([98])) [BYTES]) [BYTES]",
        ),
        (
            "SELECT COALESCE(NULL)",
            "coalesce(Literal(Null) [INT64]) [INT64]",
        ),
    ]);
}

#[test]
fn an_error_call_is_retyped_to_the_position_that_consumes_it() {
    assert_trees_contain(&[
        (
            "SELECT ERROR('x')",
            "error(Literal(String(\"x\")) [STRING]) [INT64]",
        ),
        (
            "SELECT CONCAT('a', ERROR('x'))",
            "concat(Literal(String(\"a\")) [STRING], \
             Cast(error(Literal(String(\"x\")) [STRING]) [STRING]) [STRING]) [STRING]",
        ),
        (
            "SELECT COALESCE('abc', ERROR('def'))",
            "coalesce(Literal(String(\"abc\")) [STRING], \
             Cast(error(Literal(String(\"def\")) [STRING]) [STRING]) [STRING]) [STRING]",
        ),
        (
            "SELECT COALESCE(ERROR('a'), ERROR('b'))",
            "coalesce(error(Literal(String(\"a\")) [STRING]) [INT64], \
             error(Literal(String(\"b\")) [STRING]) [INT64]) [INT64]",
        ),
        (
            "SELECT COALESCE(ERROR('x'), v) FROM measured",
            "coalesce(Cast(error(Literal(String(\"x\")) [STRING]) [FLOAT64]) [FLOAT64], \
             ColumnRef(measured.v#1) [FLOAT64]) [FLOAT64]",
        ),
        (
            "SELECT ERROR('x') AND true",
            "$and(Cast(error(Literal(String(\"x\")) [STRING]) [BOOL]) [BOOL], \
             Literal(Bool(true)) [BOOL]) [BOOL]",
        ),
        (
            "SELECT x FROM t WHERE ERROR('x')",
            "predicate: Cast(error(Literal(String(\"x\")) [STRING]) [BOOL]) [BOOL]",
        ),
        (
            "SELECT ERROR('x') << 1",
            "$bitwise_left_shift(error(Literal(String(\"x\")) [STRING]) [INT64], \
             Literal(Int64(1)) [INT64]) [INT64]",
        ),
        (
            "SELECT [1, ERROR('x')]",
            "$make_array(Literal(Int64(1)) [INT64], \
             error(Literal(String(\"x\")) [STRING]) [INT64]) [ARRAY<INT64>]",
        ),
        (
            "SELECT CAST(ERROR('x') AS INT64)",
            "Cast(error(Literal(String(\"x\")) [STRING]) [INT64]) [INT64]",
        ),
        (
            "SELECT SAFE_CAST(ERROR('x') AS STRING)",
            "SafeCast(error(Literal(String(\"x\")) [STRING]) [STRING]) [STRING]",
        ),
        (
            "SELECT ERROR('x') UNION ALL SELECT 'a'",
            "$col1#4 := Cast(ColumnRef($union_all1.$col1#1) [INT64]) [STRING]",
        ),
    ]);
    let coalesce = "No matching signature for function COALESCE\n  \
                    Argument types: INT64, STRING\n  \
                    Signature: COALESCE([T1, ...])\n    \
                    Unable to find common supertype for templated argument <T1>\n      \
                    Input types for <T1>: {INT64, STRING}";
    assert_messages(&[
        (
            "SELECT COALESCE(e, 'a') FROM (SELECT ERROR('x') AS e)",
            coalesce,
        ),
        ("SELECT COALESCE(1, CAST(ERROR('x') AS STRING))", coalesce),
    ]);
}

#[test]
fn an_error_call_is_named_null_in_every_argument_type_listing() {
    assert_messages(&[
        (
            "SELECT 'a' IN (1, ERROR('x'))",
            "No matching signature for operator IN for argument types literal STRING and \
             {INT64, NULL}",
        ),
        (
            "SELECT CASE WHEN true THEN b'a' WHEN false THEN 1 ELSE ERROR('x') END",
            "No matching signature for operator CASE; all THEN/ELSE arguments must be coercible \
             to a common type but found: BYTES, INT64; actual argument types (WHEN THEN) ELSE: \
             (BOOL BYTES) (BOOL INT64) NULL",
        ),
        (
            "SELECT [b'a', 1, ERROR('x')]",
            "Array elements of types {INT64, NULL, BYTES} do not have a common supertype",
        ),
    ]);
    let plus = err("SELECT ERROR('x') + true");
    assert!(
        plus.message()
            .starts_with("No matching signature for operator +\n  Argument types: NULL, BOOL\n"),
        "{plus:?}"
    );
}

#[test]
fn bad_builtin_calls_are_analysis_errors() {
    assert_analysis_error(&[
        "SELECT LENGTH(label, x) FROM t",
        "SELECT LENGTH(x) FROM t",
        "SELECT IFNULL(label, x) FROM t",
        "SELECT CONCAT() AS c",
        "SELECT NOSUCHFN(x) FROM t",
        "SELECT ds.length(label) FROM t",
    ]);
    // The function is spelled with its qualifier and SQL name, which for CONTAINS_SUBSTR is not
    // the written name.
    assert_upstream_replies(&[
        (
            "SELECT LENGTH(DISTINCT label) FROM t",
            "ERROR: Non-aggregate function LENGTH cannot be called with DISTINCT [at 1:8]",
        ),
        (
            "SELECT CONTAINS_SUBSTR(DISTINCT label, 'a') FROM t",
            "ERROR: Non-aggregate function DREMELGOOGLESQL:CONTAINS_SUBSTR cannot be called \
             with DISTINCT [at 1:8]",
        ),
    ]);
}

#[test]
fn aggregate_call_modifiers_resolve() {
    assert_trees_contain(&[
        (
            "SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY x DESC NULLS LAST LIMIT 5) FROM t",
            "IGNORE_NULLS ORDER BY",
        ),
        // The default null order spelled out; BigQuery refuses `DESC NULLS FIRST`.
        (
            "SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY x DESC NULLS LAST LIMIT 5) FROM t",
            "DESC NULLS LAST LIMIT Literal(Int64(5))",
        ),
        (
            "SELECT ANY_VALUE(x HAVING MAX x) FROM t",
            "HAVING MAX ColumnRef",
        ),
    ]);
    assert_resolves(&[
        "SELECT ARRAY_AGG(x IGNORE NULLS) FROM t",
        "SELECT ARRAY_AGG(x ORDER BY x) FROM t",
        "SELECT ARRAY_AGG(x LIMIT 5) FROM t",
        "SELECT SUM(x WHERE x > 1) FROM t",
    ]);
    assert_analysis_error(&[
        "SELECT ANON_COUNT(x CLAMPED BETWEEN 0 AND 1) FROM t",
        "SELECT ANON_COUNT(x WITH REPORT) FROM t",
        "SELECT ARRAY_ZIP(x AS first) FROM t",
    ]);
}

#[test]
fn an_aggregate_modifier_on_a_scalar_call_is_refused_at_the_modifier() {
    assert_upstream_replies(&[
        (
            "SELECT CONCAT('a' HAVING MAX 'a')",
            "ERROR: HAVING MAX and HAVING MIN are not supported on scalar functions [at 1:19]",
        ),
        (
            "SELECT CONCAT('a' CLAMPED BETWEEN 1 AND 2)",
            "ERROR: The CLAMPED BETWEEN clause is not allowed in the function call arguments \
             for function CONCAT [at 1:8]",
        ),
        (
            "SELECT CONCAT('a' ORDER BY 'a')",
            "ERROR: ORDER BY in arguments is not supported on scalar functions [at 1:19]",
        ),
        (
            "SELECT CONCAT('a' LIMIT 1)",
            "ERROR: LIMIT in arguments is not supported on scalar functions [at 1:19]",
        ),
        (
            "SELECT CONCAT('a' GROUP BY 'a')",
            "ERROR: GROUP BY in arguments is not supported on scalar functions [at 1:19]",
        ),
        (
            "SELECT CONCAT('a' WHERE true)",
            "ERROR: WHERE in arguments is not supported on scalar functions [at 1:19]",
        ),
        (
            "SELECT ABS(ANY_VALUE(x) GROUP BY label) FROM t",
            "ERROR: GROUP BY in arguments is not supported on scalar functions [at 1:25]",
        ),
    ]);
}

#[test]
fn model_and_sequence_arguments_are_refused_after_function_lookup() {
    // The gates come after the function lookup and the analytic placement check but before
    // signature matching, so DISTINCT and a wrong argument count lose to them.
    assert_service_replies(&[
        (
            "SELECT COUNT(MODEL sq_scratch.m)",
            "Model args are not supported at [1:14]",
        ),
        (
            "SELECT SUM(MODEL sq_scratch.m)",
            "Model args are not supported at [1:12]",
        ),
        (
            "SELECT CONCAT(MODEL sq_scratch.m, 'a')",
            "Model args are not supported at [1:15]",
        ),
        (
            "SELECT COUNT(1, MODEL sq_scratch.m)",
            "Model args are not supported at [1:17]",
        ),
        (
            "SELECT COUNT(DISTINCT MODEL sq_scratch.m)",
            "Model args are not supported at [1:23]",
        ),
        (
            "SELECT COUNT(SEQUENCE sq_scratch.s)",
            "Sequence args are not supported at [1:14]",
        ),
        (
            "SELECT LOWER(SEQUENCE sq_scratch.s)",
            "Sequence args are not supported at [1:14]",
        ),
        (
            "SELECT SUM(SEQUENCE s1) FROM t",
            "Sequence args are not supported at [1:12]",
        ),
        (
            "SELECT foo(MODEL sq_scratch.m)",
            "Function not found: foo at [1:8]",
        ),
        (
            "SELECT foo(SEQUENCE sq_scratch.s)",
            "Function not found: foo at [1:8]",
        ),
        (
            "SELECT COUNT(MODEL sq_scratch.m) OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
    ]);
}

#[test]
fn a_catalog_tvf_in_scalar_call_position_is_not_expected_there() {
    let catalog = SimpleCatalog::new().with_table_valued_function(SimpleTableValuedFunction::new(
        ["ML", "PREDICT"],
        vec![TableValuedFunctionSignature {
            arguments: vec![TableValuedFunctionArgument::any_relation()],
            result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                "predicted",
                Type::Float64,
            )]),
        }],
        TableValuedFunctionOutput::Fixed(vec![Column::new("predicted", Type::Float64)]),
    ));
    // When the scalar lookup misses, the table-valued lookup keeps the SAFE prefix in its path.
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT ML.PREDICT(MODEL sq_scratch.m)",
                "Table-valued function is not expected here: ML.PREDICT at [1:8]",
            ),
            (
                "SELECT ML.PREDICT(1)",
                "Table-valued function is not expected here: ML.PREDICT at [1:8]",
            ),
            (
                "SELECT SAFE.ML.PREDICT(1)",
                "Function not found: ML.PREDICT at [1:8]",
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn only_any_value_takes_a_having_modifier() {
    assert_service_replies(&[
        (
            "SELECT VARIANCE(x HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function variance.",
        ),
        (
            "SELECT ANY_VALUE(x HAVING MAX y), ANY_VALUE(x HAVING MIN y) \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
    assert_messages(&[
        (
            "SELECT SAFE.SUM(x HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT COUNT(DISTINCT [x] HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
    ]);
}

#[test]
fn argument_values_resolve_before_their_names_are_refused() {
    assert_service_replies(&[
        (
            "SELECT EDIT_DISTANCE('a', max_distance => no_such, 'b')",
            "Unrecognized name: no_such at [1:43]",
        ),
        (
            "SELECT MAKE_INTERVAL(day => no_such, day => 2)",
            "Unrecognized name: no_such at [1:29]",
        ),
        (
            "SELECT EDIT_DISTANCE('a', max_distance => 1, 'b')",
            "Call to function GoogleSQL:edit_distance must not specify positional arguments \
             after named arguments; named arguments must be specified last in the argument \
             list at [1:27]",
        ),
    ]);
}

#[test]
fn coalesce_with_no_arguments_has_no_type_to_return() {
    let error = err("SELECT COALESCE()");
    assert_eq!(
        error.analysis_kind(),
        Some(AnalysisKind::NoMatchingSignature)
    );
    assert_eq!(
        error.message(),
        "No matching signature for function COALESCE with no arguments\n  \
         Signature: COALESCE([T1, ...])\n    \
         Unable to determine type for function return type of kind T1"
    );
}

#[test]
fn in_subquery_casts_only_between_unequal_equivalent_types() {
    assert_trees_contain(&[(
        "SELECT STRUCT(1 AS a) IN (SELECT STRUCT(1 AS b))",
        "Cast(ColumnRef($expr_subquery.$col1#1) [STRUCT<b INT64>]) [STRUCT<a INT64>]",
    )]);
    let equal = resolved("SELECT STRUCT(1 AS a) IN (SELECT STRUCT(1 AS a))");
    assert!(!equal.contains("in_subquery_cast"), "{equal}");
    assert_messages(&[(
        "SELECT 'a' IN (SELECT 1)",
        "Cannot execute IN subquery with uncomparable types STRING and INT64",
    )]);
}

#[test]
fn an_array_position_coerces_to_int64() {
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![
            Column::new("i32", Type::Int32),
            Column::new("u32", Type::Uint32),
            Column::new("s", Type::String),
        ],
    ));
    for column in ["i32", "u32"] {
        let sql = format!("SELECT [1,2][OFFSET({column})] FROM narrow");
        let tree = super::analyzed_against(&narrow, &sql).debug_string();
        assert!(tree.contains("$array_at_offset("), "for `{sql}`:\n{tree}");
        assert!(
            tree.contains("Cast(ColumnRef(narrow."),
            "for `{sql}`:\n{tree}"
        );
    }
    assert_replies_against(
        &narrow,
        &[(
            "SELECT [1,2][OFFSET(s)] FROM narrow",
            "Array position in [] must be coercible to INT64 type, but has type STRING",
        )],
        super::message,
    );
}

#[test]
fn an_aliased_builtin_reports_the_written_name_in_its_rejection() {
    assert_messages(&[
        (
            "SELECT CHARACTER_LENGTH(TRUE)",
            "No matching signature for function CHARACTER_LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: CHARACTER_LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING",
        ),
        (
            "SELECT OCTET_LENGTH(TRUE)",
            "No matching signature for function OCTET_LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: OCTET_LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: OCTET_LENGTH(BYTES)\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES",
        ),
        (
            "SELECT SUBSTRING(TRUE, 1)",
            "No matching signature for function SUBSTRING\n  \
             Argument types: BOOL, INT64\n  \
             Signature: SUBSTRING(STRING, INT64, [INT64])\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: SUBSTRING(BYTES, INT64, [INT64])\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES",
        ),
        (
            "SELECT CEILING('a')",
            "No matching signature for function CEILING\n  \
             Argument types: STRING\n  \
             Signature: CEILING(FLOAT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: CEILING(NUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: CEILING(BIGNUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC",
        ),
        (
            "SELECT POWER('a','b')",
            "No matching signature for function POWER\n  \
             Argument types: STRING, STRING\n  \
             Signature: POWER(FLOAT64, FLOAT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
             Signature: POWER(NUMERIC, NUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
             Signature: POWER(BIGNUMERIC, BIGNUMERIC)\n    \
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC",
        ),
        (
            "SELECT LeNgTh(TRUE)",
            "No matching signature for function LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: LENGTH(BYTES)\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES",
        ),
    ]);
}

#[test]
fn a_chained_call_resolves_to_the_tree_of_its_ordinary_spelling() {
    for (chained, ordinary) in [
        ("SELECT (1-5).abs()", "SELECT abs(1-5)"),
        (
            "SELECT \"abc\".concat(\"def\").substr(2,2)",
            "SELECT substr(concat(\"abc\", \"def\"), 2, 2)",
        ),
        (
            "SELECT \"2023-01-01\".date_add(interval 1 year)",
            "SELECT date_add(\"2023-01-01\", interval 1 year)",
        ),
        ("SELECT true.if(1,4)", "SELECT if(true,1,4)"),
        (
            "SELECT (Key).sum() FROM KeyValue",
            "SELECT sum(Key) FROM KeyValue",
        ),
        (
            "SELECT (Value).count(distinct) FROM KeyValue",
            "SELECT count(distinct Value) FROM KeyValue",
        ),
        (
            "SELECT (Key).sum() OVER () FROM KeyValue",
            "SELECT sum(Key) OVER () FROM KeyValue",
        ),
    ] {
        assert_eq!(resolved(chained), resolved(ordinary), "for `{chained}`");
    }
}

#[test]
fn a_chained_calls_rejections_name_the_function_and_not_the_base() {
    // A chained call's errors are positioned at the function name rather than at the base.
    assert_upstream_replies(&[
        (
            "SELECT (bad_column).abs()",
            "ERROR: Unrecognized name: bad_column [at 1:9]",
        ),
        (
            "SELECT bad_f1().bad_f2().bad_f3()",
            "ERROR: Function not found: bad_f1 [at 1:8]",
        ),
        (
            "SELECT (Value).count(*) FROM KeyValue",
            "ERROR: Argument * can only be used in COUNT(*) [at 1:22]",
        ),
        (
            "SELECT (Key).grouping() FROM KeyValue GROUP BY Key",
            "ERROR: Function `grouping` does not support chained function calls [at 1:14]",
        ),
        (
            "SELECT (123).sqrt(distinct)",
            "ERROR: Non-aggregate function SQRT cannot be called with DISTINCT [at 1:14]",
        ),
        (
            "SELECT (Key).sum(GROUP BY Value) FROM KeyValue",
            "ERROR: Chained function call cannot use multi-level aggregation [at 1:14]",
        ),
        (
            "SELECT (Key).sum(1 CLAMPED BETWEEN 2 AND 3) FROM KeyValue",
            "ERROR: Chained function call cannot use CLAMPED BETWEEN [at 1:14]",
        ),
        (
            "SELECT (1).net.ip_from_string()",
            "ERROR: Function not found: ip_from_string; Calling multi-part function names in \
             chained call syntax requires parentheses; Did you mean .(net.ip_from_string)(...)? \
             [at 1:16]",
        ),
        (
            "SELECT Key.sqrt() FROM KeyValue",
            "ERROR: Function not found: Key.sqrt; Chained function calls require parentheses on \
             input paths; Did you mean (Key).sqrt(...)? [at 1:8]",
        ),
        (
            "SELECT 'abc'.rand()",
            "ERROR: No matching signature for function RAND\n  \
             Argument types: STRING (from chained function call input)\n  \
             Signature: RAND()\n    \
             Signature accepts at most 0 arguments, found 1 argument (including chained \
             function call input) [at 1:14]",
        ),
        (
            "SELECT 'abc'.substr()",
            "ERROR: No matching signature for function SUBSTR\n  \
             Argument types: STRING (from chained function call input)\n  \
             Signature: SUBSTR(STRING, INT64, [INT64])\n    \
             Signature requires at least 2 arguments, found 1 argument (including chained \
             function call input)\n  \
             Signature: SUBSTR(BYTES, INT64, [INT64])\n    \
             Signature requires at least 2 arguments, found 1 argument (including chained \
             function call input) [at 1:14]",
        ),
        // An analytic call carries no chained-input note.
        (
            "SELECT (Key).sum(1) OVER () FROM KeyValue",
            "ERROR: No matching signature for aggregate function SUM\n  \
             Argument types: INT64, INT64\n  \
             Signature: SUM(INT64)\n    \
             Signature accepts at most 1 argument, found 2 arguments\n  \
             Signature: SUM(FLOAT64)\n    \
             Signature accepts at most 1 argument, found 2 arguments\n  \
             Signature: SUM(NUMERIC)\n    \
             Signature accepts at most 1 argument, found 2 arguments\n  \
             Signature: SUM(BIGNUMERIC)\n    \
             Signature accepts at most 1 argument, found 2 arguments\n  \
             Signature: SUM(INTERVAL)\n    \
             Signature accepts at most 1 argument, found 2 arguments [at 1:14]",
        ),
        // The base's error wins, and no `.(safe.grouping)()` suggestion is offered.
        (
            "SELECT (Key).safe.grouping() FROM KeyValue GROUP BY Key",
            "ERROR: Cannot access field safe on a value with type INT64 [at 1:14]",
        ),
    ]);
}

#[test]
fn a_struct_argument_coerces_field_by_field_to_a_struct_parameter() {
    // An untyped NULL field coerces to the parameter's field type, so the key-chain calls get
    // past signature matching to their direct-output refusal.
    assert_service_replies(&[
        (
            "SELECT OBJ.FETCH_METADATA(('gs://b/o', NULL, NULL, NULL))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT ML.CONVERT_COLOR_SPACE(([1, 1, 3], NULL), 'HSV')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            r"SELECT AEAD.DECRYPT_STRING(('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'\x01', NULL), b'c', 'd')",
            "The STRUCT input to encryption functions must be the direct output of \
             KEYS.KEYSET_CHAIN function without transformations.",
        ),
        (
            "SELECT DLP_DETERMINISTIC_ENCRYPT(('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', NULL), 'plaintext', '')",
            "The STRUCT input to dlp encryption functions must be the direct output of \
             DLP_KEY_CHAIN function without transformations.",
        ),
    ]);
}
