use super::{
    ACCEPTED, assert_divergences, assert_outcomes, assert_outcomes_against, assert_resolves,
    assert_trees_contain, rejected, resolved,
};
use bigquerysql::ErrorKind;
use bigquerysql::catalog::{
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Type};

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
                    Input types for <T1>: {INT64, STRING} at [1:8]";
    assert_outcomes(&[
        (
            "SELECT COALESCE(e, 'a') FROM (SELECT ERROR('x') AS e)",
            coalesce,
        ),
        ("SELECT COALESCE(1, CAST(ERROR('x') AS STRING))", coalesce),
    ]);
}

#[test]
fn an_error_call_is_named_null_in_every_argument_type_listing() {
    assert_outcomes(&[
        (
            "SELECT 'a' IN (1, ERROR('x'))",
            "No matching signature for operator IN for argument types literal STRING and \
             {INT64, NULL} at [1:12]",
        ),
        (
            "SELECT CASE WHEN true THEN b'a' WHEN false THEN 1 ELSE ERROR('x') END",
            "No matching signature for operator CASE; all THEN/ELSE arguments must be coercible \
             to a common type but found: BYTES, INT64; actual argument types (WHEN THEN) ELSE: \
             (BOOL BYTES) (BOOL INT64) NULL at [1:8]",
        ),
        (
            "SELECT [b'a', 1, ERROR('x')]",
            "Array elements of types {INT64, NULL, BYTES} do not have a common supertype at [1:8]",
        ),
    ]);
    let plus = rejected("SELECT ERROR('x') + true");
    assert!(
        plus.message()
            .starts_with("No matching signature for operator +\n  Argument types: NULL, BOOL\n"),
        "{plus:?}"
    );
}

#[test]
fn bad_builtin_calls_are_analysis_errors() {
    assert_outcomes(&[
        (
            "SELECT LENGTH(label, x) FROM t",
            "No matching signature for function LENGTH\n  Argument types: STRING, INT64\n  \
             Signature: LENGTH(STRING)\n    Signature accepts at most 1 argument, found 2 \
             arguments\n  Signature: LENGTH(BYTES)\n    Signature accepts at most 1 argument, \
             found 2 arguments at [1:8]",
        ),
        (
            "SELECT LENGTH(x) FROM t",
            "No matching signature for function LENGTH\n  Argument types: INT64\n  Signature: \
             LENGTH(STRING)\n    Argument 1: Unable to coerce type INT64 to expected type \
             STRING\n  Signature: LENGTH(BYTES)\n    Argument 1: Unable to coerce type INT64 to \
             expected type BYTES at [1:8]",
        ),
        (
            "SELECT IFNULL(label, x) FROM t",
            "No matching signature for function IFNULL\n  Argument types: STRING, INT64\n  \
             Signature: IFNULL(T1, T1)\n    Unable to find common supertype for templated \
             argument <T1>\n      Input types for <T1>: {INT64, STRING} at [1:8]",
        ),
        (
            "SELECT CONCAT() AS c",
            "No matching signature for function CONCAT with no arguments\n  Signature: \
             CONCAT(STRING, [STRING, ...])\n    Signature requires at least 1 argument, found 0 \
             arguments\n  Signature: CONCAT(BYTES, [BYTES, ...])\n    Signature requires at least \
             1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT NOSUCHFN(x) FROM t",
            "Function not found: NOSUCHFN at [1:8]",
        ),
        (
            "SELECT ds.length(label) FROM t",
            "Function not found: ds.length; Chained function calls require parentheses on input \
             paths; Did you mean (ds).length(...)? at [1:8]",
        ),
    ]);
    // The function is spelled with its qualifier and SQL name, which for CONTAINS_SUBSTR is not
    // the written name.
    assert_outcomes(&[
        (
            "SELECT LENGTH(DISTINCT label) FROM t",
            "Non-aggregate function LENGTH cannot be called with DISTINCT at [1:8]",
        ),
        (
            "SELECT CONTAINS_SUBSTR(DISTINCT label, 'a') FROM t",
            "Non-aggregate function DREMELGOOGLESQL:CONTAINS_SUBSTR cannot be called \
             with DISTINCT at [1:8]",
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
    assert_outcomes(&[
        (
            "SELECT ANON_COUNT(x CLAMPED BETWEEN 0 AND 1) FROM t",
            "Function not found: ANON_COUNT at [1:8]",
        ),
        (
            "SELECT ANON_COUNT(x WITH REPORT) FROM t",
            "Function not found: ANON_COUNT at [1:8]",
        ),
        (
            "SELECT ARRAY_ZIP(x AS first) FROM t",
            "Function not found: ARRAY_ZIP at [1:8]",
        ),
    ]);
}

#[test]
fn a_scalar_call_refuses_aggregate_modifiers_at_the_modifier() {
    assert_outcomes(&[
        (
            "SELECT CONCAT('a' HAVING MAX 'a')",
            "HAVING MAX and HAVING MIN are not supported on scalar functions at [1:19]",
        ),
        (
            "SELECT CONCAT('a' CLAMPED BETWEEN 1 AND 2)",
            "The CLAMPED BETWEEN clause is not allowed in the function call arguments \
             for function CONCAT at [1:8]",
        ),
        (
            "SELECT CONCAT('a' ORDER BY 'a')",
            "ORDER BY in arguments is not supported on scalar functions at [1:19]",
        ),
        (
            "SELECT CONCAT('a' LIMIT 1)",
            "LIMIT in arguments is not supported on scalar functions at [1:19]",
        ),
        (
            "SELECT CONCAT('a' GROUP BY 'a')",
            "GROUP BY in arguments is not supported on scalar functions at [1:19]",
        ),
        (
            "SELECT CONCAT('a' WHERE true)",
            "WHERE in arguments is not supported on scalar functions at [1:19]",
        ),
        (
            "SELECT ABS(ANY_VALUE(x) GROUP BY label) FROM t",
            "GROUP BY in arguments is not supported on scalar functions at [1:25]",
        ),
    ]);
}

#[test]
fn model_and_sequence_arguments_are_refused_after_function_lookup() {
    // The gates come after the function lookup and the analytic placement check but before
    // signature matching, so DISTINCT and a wrong argument count lose to them.
    assert_outcomes(&[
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
    assert_outcomes_against(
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
    );
}

#[test]
fn only_any_value_takes_a_having_modifier() {
    assert_outcomes(&[
        (
            "SELECT VARIANCE(x HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function variance.",
        ),
        (
            "SELECT ANY_VALUE(x HAVING MAX y), ANY_VALUE(x HAVING MIN y) \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            ACCEPTED,
        ),
    ]);
    assert_outcomes(&[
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
    assert_outcomes(&[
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
    let error = rejected("SELECT COALESCE()");
    assert_eq!(
        error.kind(),
        ErrorKind::Analysis(AnalysisKind::NoMatchingSignature)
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
    assert_outcomes(&[(
        "SELECT 'a' IN (SELECT 1)",
        "Cannot execute IN subquery with uncomparable types STRING and INT64 at [1:8]",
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
    assert_outcomes_against(
        &narrow,
        &[(
            "SELECT [1,2][OFFSET(s)] FROM narrow",
            "Array position in [] must be coercible to INT64 type, but has type STRING at [1:21]",
        )],
    );
}

#[test]
fn an_aliased_builtin_reports_the_written_name_in_its_rejection() {
    assert_outcomes(&[
        (
            "SELECT CHARACTER_LENGTH(TRUE)",
            "No matching signature for function CHARACTER_LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: CHARACTER_LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING at [1:8]",
        ),
        (
            "SELECT OCTET_LENGTH(TRUE)",
            "No matching signature for function OCTET_LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: OCTET_LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: OCTET_LENGTH(BYTES)\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
        ),
        (
            "SELECT SUBSTRING(TRUE, 1)",
            "No matching signature for function SUBSTRING\n  \
             Argument types: BOOL, INT64\n  \
             Signature: SUBSTRING(STRING, INT64, [INT64])\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: SUBSTRING(BYTES, INT64, [INT64])\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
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
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC at [1:8]",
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
             Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC at [1:8]",
        ),
        (
            "SELECT LeNgTh(TRUE)",
            "No matching signature for function LENGTH\n  \
             Argument types: BOOL\n  \
             Signature: LENGTH(STRING)\n    \
             Argument 1: Unable to coerce type BOOL to expected type STRING\n  \
             Signature: LENGTH(BYTES)\n    \
             Argument 1: Unable to coerce type BOOL to expected type BYTES at [1:8]",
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
    assert_outcomes(&[
        (
            "SELECT (bad_column).abs()",
            "Unrecognized name: bad_column at [1:9]",
        ),
        (
            "SELECT bad_f1().bad_f2().bad_f3()",
            "Function not found: bad_f1 at [1:8]",
        ),
        (
            "SELECT (Value).count(*) FROM KeyValue",
            "Argument * can only be used in COUNT(*) at [1:22]",
        ),
        (
            "SELECT (Key).grouping() FROM KeyValue GROUP BY Key",
            "Function `grouping` does not support chained function calls at [1:14]",
        ),
        (
            "SELECT (123).sqrt(distinct)",
            "Non-aggregate function SQRT cannot be called with DISTINCT at [1:14]",
        ),
        (
            "SELECT (Key).sum(GROUP BY Value) FROM KeyValue",
            "Chained function call cannot use multi-level aggregation at [1:14]",
        ),
        (
            "SELECT (Key).sum(1 CLAMPED BETWEEN 2 AND 3) FROM KeyValue",
            "Chained function call cannot use CLAMPED BETWEEN at [1:14]",
        ),
        (
            "SELECT (1).net.ip_from_string()",
            "Function not found: ip_from_string; Calling multi-part function names in \
             chained call syntax requires parentheses; Did you mean .(net.ip_from_string)(...)? at [1:16]",
        ),
        (
            "SELECT Key.sqrt() FROM KeyValue",
            "Function not found: Key.sqrt; Chained function calls require parentheses on \
             input paths; Did you mean (Key).sqrt(...)? at [1:8]",
        ),
        (
            "SELECT 'abc'.rand()",
            "No matching signature for function RAND\n  \
             Argument types: STRING (from chained function call input)\n  \
             Signature: RAND()\n    \
             Signature accepts at most 0 arguments, found 1 argument (including chained \
             function call input) at [1:14]",
        ),
        (
            "SELECT 'abc'.substr()",
            "No matching signature for function SUBSTR\n  \
             Argument types: STRING (from chained function call input)\n  \
             Signature: SUBSTR(STRING, INT64, [INT64])\n    \
             Signature requires at least 2 arguments, found 1 argument (including chained \
             function call input)\n  \
             Signature: SUBSTR(BYTES, INT64, [INT64])\n    \
             Signature requires at least 2 arguments, found 1 argument (including chained \
             function call input) at [1:14]",
        ),
        // An analytic call carries no chained-input note.
        (
            "SELECT (Key).sum(1) OVER () FROM KeyValue",
            "No matching signature for aggregate function SUM\n  \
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
             Signature accepts at most 1 argument, found 2 arguments at [1:14]",
        ),
        // The base's error wins, and no `.(safe.grouping)()` suggestion is offered.
        (
            "SELECT (Key).safe.grouping() FROM KeyValue GROUP BY Key",
            "Cannot access field safe on a value with type INT64 at [1:14]",
        ),
    ]);
}

#[test]
fn a_struct_argument_coerces_field_by_field_to_a_struct_parameter() {
    // An untyped NULL field coerces to the parameter's field type, so the key-chain calls get
    // past signature matching to their direct-output refusal.
    assert_outcomes(&[
        (
            "SELECT OBJ.FETCH_METADATA(('gs://b/o', NULL, NULL, NULL))",
            ACCEPTED,
        ),
        (
            "SELECT ML.CONVERT_COLOR_SPACE(([1, 1, 3], NULL), 'HSV')",
            ACCEPTED,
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

#[test]
fn composite_arguments_without_a_supertype_match_no_signature() {
    assert_outcomes(&[
        (
            "SELECT IF(true, CAST(NULL AS ARRAY<INT64>), \
                  CAST(NULL AS ARRAY<STRING>))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, ARRAY<INT64>, ARRAY<STRING>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {ARRAY<INT64>, ARRAY<STRING>} at [1:8]",
        ),
        (
            "SELECT IF(true, STRUCT(1 AS a), STRUCT('x' AS a))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, STRUCT<a INT64>, STRUCT<a STRING>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a INT64>, STRUCT<a STRING>} at [1:8]",
        ),
        (
            "SELECT COALESCE(STRUCT(1 AS a), STRUCT(1.5 AS a), STRUCT('x' AS a))",
            "No matching signature for function COALESCE\n  \
                   Argument types: STRUCT<a INT64>, STRUCT<a FLOAT64>, STRUCT<a STRING>\n  \
                   Signature: COALESCE([T1, ...])\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a DOUBLE>, STRUCT<a INT64>, STRUCT<a STRING>} \
                   at [1:8]",
        ),
        (
            "SELECT IF(true, STRUCT(STRUCT(1 AS x) AS a, 'x' AS b), \
                  STRUCT(STRUCT(1.5 AS x) AS a, true AS b))",
            "No matching signature for function IF\n  \
                   Argument types: BOOL, STRUCT<a STRUCT<x INT64>, b STRING>, \
                   STRUCT<a STRUCT<x FLOAT64>, b BOOL>\n  \
                   Signature: IF(BOOL, T1, T1)\n    \
                   Unable to find common supertype for templated argument <T1>\n      \
                   Input types for <T1>: {STRUCT<a STRUCT<x DOUBLE>, b BOOL>, \
                   STRUCT<a STRUCT<x INT64>, b STRING>} at [1:8]",
        ),
    ]);
}

#[test]
fn array_is_distinct_on_floats_is_reported_between_aggregate_and_naming_rules() {
    const REFUSED: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const DISTINCT_ARRAY: &str = "Aggregate functions with DISTINCT cannot be used with \
        arguments of type ARRAY";
    assert_outcomes(&[
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), SAFE.COUNT(*) \
                  FROM UNNEST([1]) AS x",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), COUNT(DISTINCT [1]) \
                  FROM UNNEST([1]) AS x",
            DISTINCT_ARRAY,
        ),
        (
            "CREATE TABLE sq_scratch.zz_aid_t3 OPTIONS(use_longest_match = true) \
                  AS SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  COLLATE('a', 'binary')",
            REFUSED,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  ([1] IS DISTINCT FROM [2])",
            REFUSED,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)), \
                  ARRAY_AGG(DISTINCT x) OVER () FROM UNNEST([1]) AS x",
            REFUSED,
        ),
        (
            "SELECT AS VALUE ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            REFUSED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_aid_t2 AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS _PARTITIONX",
            REFUSED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_aid_t4 CLUSTER BY a, a AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS a",
            REFUSED,
        ),
    ]);
}

#[test]
fn safe_and_array_is_distinct_refusals_are_reported_in_tree_order() {
    const ASCII: &str = "SAFE with function ascii is not supported.";
    const ARRAY: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const LENGTH: &str = "SAFE with function length is not supported.";
    const MD5: &str = "SAFE with function md5 is not supported.";
    const DISTINCT: &str = "SAFE with function array_is_distinct is not supported.";
    const STRUCT: &str =
        "Type ARRAY<STRUCT<a INT64>> is not supported by ARRAY_IS_DISTINCT function.";
    const INCLUDES: &str = "Function ARRAY_INCLUDES is not yet implemented.";
    assert_outcomes(&[
        (
            "SELECT SAFE.ASCII(b'a') AS a, SAFE.SUM(x) AS b FROM UNNEST([1]) x",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT SAFE.SUM(x) AS b, SAFE.ASCII(b'a') AS a FROM UNNEST([1]) x",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT SAFE.ASCII(b'a') AS a, ARRAY_IS_DISTINCT([1.0]) AS b",
            ASCII,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([1.0]) AS b, SAFE.ASCII(b'a') AS a",
            ARRAY,
        ),
        (
            "SELECT SAFE.ASCII(b'a') AS a FROM (SELECT 1 AS y) \
                  TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
        ),
        ("SELECT SAFE.ASCII(b'a') AS a, SAFE.LENGTH('a') AS b", ASCII),
        (
            "SELECT SAFE.LENGTH(CAST(ARRAY_IS_DISTINCT([1.0]) AS STRING))",
            LENGTH,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([1.0]) OR SAFE.LENGTH('a') IS NULL",
            ARRAY,
        ),
        ("SELECT SAFE.ASCII(SAFE.MD5('a'))", ASCII),
        ("SELECT SAFE.ASCII(CAST(SAFE.MD5('a') AS STRING))", MD5),
        ("SELECT SAFE.ASCII('a')", ACCEPTED),
        ("SELECT SAFE.ARRAY_IS_DISTINCT([1])", DISTINCT),
        ("SELECT SAFE.ARRAY_IS_DISTINCT([1.0])", DISTINCT),
        // Neither refusal outranks the other: both answer with the GROUP BY key, the resolved
        // tree's first.
        (
            "SELECT COUNT(ARRAY_IS_DISTINCT([1.0])) FROM UNNEST([1]) AS x GROUP BY SAFE.LENGTH('a')",
            LENGTH,
        ),
        (
            "SELECT COUNT(SAFE.LENGTH('a')) FROM UNNEST([1]) AS x GROUP BY ARRAY_IS_DISTINCT([1.0])",
            ARRAY,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([1.0]) FROM UNNEST([1]) AS x WHERE SAFE.LENGTH('a') > 0",
            LENGTH,
        ),
        (
            "SELECT SAFE.LENGTH('a') FROM UNNEST([1]) AS x WHERE ARRAY_IS_DISTINCT([1.0])",
            ARRAY,
        ),
    ]);
    // BigQuery checks SAFE on entering a call and the ARRAY_IS_DISTINCT element type or
    // ARRAY_INCLUDES on leaving it, so a refused call nested inside answers first.
    assert_outcomes(&[
        (
            "SELECT ARRAY_IS_DISTINCT([CAST(SAFE.ASCII(b'a') AS FLOAT64)])",
            ASCII,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 1.0, 2.0)])",
            STRUCT,
        ),
        (
            "SELECT ARRAY_INCLUDES([IF(ARRAY_IS_DISTINCT([1.0]), 1, 2)], 1)",
            ARRAY,
        ),
        (
            "SELECT ARRAY_IS_DISTINCT([IF(ARRAY_INCLUDES([1], 1), 1.0, 2.0)])",
            INCLUDES,
        ),
    ]);
}

#[test]
fn array_is_distinct_on_floats_is_allowed_in_stored_bodies() {
    const REFUSED: &str = "Type ARRAY<DOUBLE> is not supported by ARRAY_IS_DISTINCT function.";
    const UNGROUPABLE: &str = "ARRAY_IS_DISTINCT cannot be used on argument of type \
        ARRAY<GEOGRAPHY> because the array's element type does not support grouping at [1:43]";
    assert_outcomes(&[
        (
            "CREATE VIEW sq_scratch.zz_aid_v AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_aid_v AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)) AS b",
            UNGROUPABLE,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
                  (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)))",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_aid_f() AS \
                  (ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<GEOGRAPHY>)))",
            UNGROUPABLE,
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_aid_tf() AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.zz_aid_t AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            REFUSED,
        ),
        (
            "ASSERT ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>))",
            REFUSED,
        ),
        (
            "CREATE MODEL sq_scratch.zz_aid_m \
                  OPTIONS(model_type='linear_reg', input_label_cols=['label']) AS SELECT \
                  1 AS label, ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS f",
            REFUSED,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.zz_aid_mv AS SELECT \
                  ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b, COUNT(*) AS c \
                  FROM sq_scratch.gt_person GROUP BY 1",
            REFUSED,
        ),
        (
            "CREATE TEMP TABLE zz_aid_tt AS SELECT \
                ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
            "Use of CREATE TEMPORARY TABLE requires a script or session",
        ),
    ]);
    // BigQuery checks the referenced table's primary key, which this catalog cannot answer,
    // before this rule.
    assert_divergences(&[(
        "CREATE TABLE sq_scratch.zz_aid_fk2 (a INT64, b BOOL, FOREIGN KEY (a) \
                REFERENCES sq_scratch.gt_person(id) NOT ENFORCED) AS SELECT 1 AS a, \
                ARRAY_IS_DISTINCT(CAST(NULL AS ARRAY<FLOAT64>)) AS b",
        ACCEPTED,
        "Table sq_scratch.gt_person does not have Primary Key constraints",
    )]);
}
