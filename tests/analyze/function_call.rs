use super::reply;
use super::udf_stub::StubFunction;
use super::{
    ACCEPTED_OUTRIGHT, analyzed, assert_analysis_error, assert_analysis_messages,
    assert_replies_against, assert_resolved_contains, assert_service_replies,
    assert_service_replies_with_evidence, assert_upstream_replies_with_evidence, err, resolved,
};
use bigquerysql::analyze;
use bigquerysql::{
    AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, SimpleTableValuedFunction,
    TableValuedFunctionArgument, TableValuedFunctionOutput, TableValuedFunctionResult,
    TableValuedFunctionSignature, Type,
};

#[test]
fn catalog_diagnostic_spelling_is_independent_of_function_identity_and_named_binding_spelling() {
    use bigquerysql::{
        ArgumentCardinality, FunctionKind, UserDefinedArgumentInfo, UserDefinedArgumentType,
        UserDefinedFunction, UserDefinedFunctionNameOptions, UserDefinedFunctionSignature,
    };

    #[derive(Debug)]
    struct NamedFunction {
        function: StubFunction,
        options: Option<UserDefinedFunctionNameOptions<'static>>,
    }
    impl UserDefinedFunction for NamedFunction {
        fn name_options(&self) -> Option<UserDefinedFunctionNameOptions<'_>> {
            self.options
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn name_path(&self) -> &[String] {
            self.function.name_path()
        }
        fn kind(&self) -> FunctionKind {
            self.function.kind()
        }
        fn signatures(&self) -> &[UserDefinedFunctionSignature] {
            self.function.signatures()
        }
    }
    for (policy, header, signature) in [
        (None, "MiXeD", "MiXeD"),
        (Some((false, false)), "MiXeD", "MiXeD"),
        (Some((false, true)), "Group:MiXeD", "MiXeD"),
        (Some((true, false)), "MIXED", "MIXED"),
        (Some((true, true)), "GROUP:MIXED", "MIXED"),
    ] {
        let catalog = SimpleCatalog::new().with_function(NamedFunction {
            function: StubFunction::new(
                ["MiXeD"],
                vec![UserDefinedFunctionSignature {
                    arguments: ["x", "y"]
                        .into_iter()
                        .map(|name| UserDefinedArgumentInfo {
                            name: Some(name.to_owned()),
                            ty: UserDefinedArgumentType::Concrete(Type::Int64),
                            cardinality: ArgumentCardinality::Required,
                            is_not_aggregate: false,
                        })
                        .collect(),
                    result_type: Type::Bool,
                }],
            ),
            options: policy.map(|(upper, grouped)| UserDefinedFunctionNameOptions {
                group: "Group",
                uses_upper_case_sql_name: upper,
                sql_name_includes_group: grouped,
            }),
        });
        assert!(analyze("SELECT MiXeD(1, 2)", &catalog).is_ok());
        let error = analyze("SELECT MiXeD('bad', 2)", &catalog).unwrap_err();
        assert_eq!(
            error.upstream_string(),
            format!(
                "ERROR: No matching signature for function {header}\n  \
                 Argument types: STRING, INT64\n  Signature: {signature}(INT64, INT64)\n    \
                 Argument 1: Unable to coerce type STRING to expected type INT64 [at 1:8]"
            )
        );
        let error = analyze("SELECT MiXeD(x => 1, X => 2)", &catalog).unwrap_err();
        if policy.is_some() {
            assert_eq!(
                error.upstream_string(),
                "ERROR: Duplicate named argument X found in call to function Group:MiXeD \
                 [at 1:22]"
            );
        } else {
            assert!(matches!(error, Error::Unsupported { .. }));
        }
    }
}

#[test]
fn overloads_are_chosen_by_argument_type_and_a_variadic_call_keeps_every_argument() {
    assert_resolved_contains(&[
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
    ]);
}

#[test]
fn an_error_call_is_retyped_to_the_position_that_consumes_it() {
    assert_resolved_contains(&[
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
    for (sql, types) in [
        (
            "SELECT COALESCE(e, 'a') FROM (SELECT ERROR('x') AS e)",
            "INT64, STRING",
        ),
        (
            "SELECT COALESCE(1, CAST(ERROR('x') AS STRING))",
            "INT64, STRING",
        ),
    ] {
        let message = err(sql).to_string();
        assert!(
            message.contains(&format!(
                "No matching signature for function COALESCE\n  Argument types: {types}\n  \
                 Signature: COALESCE([T1, ...])\n    Unable to find common supertype for \
                 templated argument <T1>\n      Input types for <T1>: {{INT64, STRING}}"
            )),
            "{sql}: {message}"
        );
    }
}

#[test]
fn an_error_call_is_named_null_in_every_argument_type_listing() {
    let message = |sql: &str| err(sql).to_string();
    assert!(
        message("SELECT ERROR('x') + true").contains("Argument types: NULL, BOOL"),
        "{}",
        message("SELECT ERROR('x') + true")
    );
    assert!(message("SELECT 'a' IN (1, ERROR('x'))").contains(
        "No matching signature for operator IN for argument types literal STRING and \
             {INT64, NULL}"
    ));
    assert!(
        message("SELECT CASE WHEN true THEN b'a' WHEN false THEN 1 ELSE ERROR('x') END")
            .contains("actual argument types (WHEN THEN) ELSE: (BOOL BYTES) (BOOL INT64) NULL")
    );
    assert!(
        message("SELECT [b'a', 1, ERROR('x')]").contains(
            "Array elements of types {INT64, NULL, BYTES} do not have a common supertype"
        )
    );
}

#[test]
fn bad_builtin_calls_and_names_absent_from_both_catalogs_are_analysis_errors() {
    assert_analysis_error(&["SELECT LENGTH(label, x) FROM t"]);
    assert_analysis_error(&["SELECT LENGTH(x) FROM t"]);
    assert_analysis_error(&["SELECT IFNULL(label, x) FROM t"]);
    assert_analysis_error(&["SELECT CONCAT() AS c"]);
    assert_analysis_error(&["SELECT NOSUCHFN(x) FROM t"]);
    assert_analysis_error(&["SELECT ds.length(label) FROM t"]);
    assert_upstream_replies_with_evidence(
        &[
            (
                "SELECT LENGTH(DISTINCT label) FROM t",
                "ERROR: Non-aggregate function LENGTH cannot be called with DISTINCT [at 1:8]",
            ),
            (
                "SELECT CONTAINS_SUBSTR(DISTINCT label, 'a') FROM t",
                "ERROR: Non-aggregate function DREMELGOOGLESQL:CONTAINS_SUBSTR cannot be called \
                 with DISTINCT [at 1:8]",
            ),
        ],
        "BigQuery-verified 2026-08-02 over SQRT, IF, CONCAT, JSON_VALUE, ST_GEOGPOINT, \
         SAFE_DIVIDE, ERROR, ARRAY_LENGTH, SESSION_USER, CURRENT_TIMESTAMP, COALESCE, \
         NORMALIZE, SAFE.SQRT and the two-part NET.IP_FROM_STRING: the sentence spells the \
         function with the qualifier and the SQL name, which for CONTAINS_SUBSTR is not the \
         written name",
    );
}

#[test]
fn aggregate_call_modifiers_resolve() {
    let array =
        resolved("SELECT ARRAY_AGG(x IGNORE NULLS ORDER BY x DESC NULLS LAST LIMIT 5) FROM t");
    assert!(array.contains("IGNORE_NULLS ORDER BY"));
    assert!(
        array.contains("DESC NULLS LAST LIMIT Literal(Int64(5))"),
        "`DESC NULLS LAST` is the default null order spelled out, which keeps the dump's \
         NullOrderMode arm covered: the other descending spelling, `DESC NULLS FIRST`, is one \
         BigQuery refuses, so that statement would no longer resolve at all.\n{array}",
    );
    assert!(resolved("SELECT ANY_VALUE(x HAVING MAX x) FROM t").contains("HAVING MAX ColumnRef"));

    for sql in [
        "SELECT ARRAY_AGG(x IGNORE NULLS) FROM t",
        "SELECT ARRAY_AGG(x ORDER BY x) FROM t",
        "SELECT ARRAY_AGG(x LIMIT 5) FROM t",
        "SELECT SUM(x WHERE x > 1) FROM t",
    ] {
        let _ = analyzed(sql);
    }

    assert_analysis_error(&[
        "SELECT ANON_COUNT(x CLAMPED BETWEEN 0 AND 1) FROM t",
        "SELECT ANON_COUNT(x WITH REPORT) FROM t",
        "SELECT ARRAY_ZIP(x AS first) FROM t",
    ]);
}

#[test]
fn model_and_sequence_arguments_raise_the_services_gates_after_the_function_lookup() {
    for (sql, reply) in [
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
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            reply,
            "BigQuery answers `{sql}` with this reply: the model and sequence argument gates fire \
             positioned at the argument, after the function lookup and the analytic-placement \
             check but before signature matching — DISTINCT and a wrong argument count both lose \
             to the gate",
        );
    }
}

#[test]
fn a_catalog_tvf_named_in_scalar_call_position_is_not_expected_there() {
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
        "the service answered these by free dry run through scripts/bq_oracle.py on 2026-08-02, \
         its catalog holding ML.PREDICT as a builtin TVF where this test's catalog holds a \
         stand-in: when the scalar function lookup misses, the table-valued lookup uses the \
         *unstripped* path, which is why the SAFE-prefixed call answers `Function not found` \
         instead",
        reply::service,
    );
}

#[test]
fn bigquery_only_allows_the_having_modifier_on_any_value() {
    assert_service_replies(&[
        (
            "SELECT SUM(x HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function sum.",
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MIN y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
        (
            "SELECT VARIANCE(x HAVING MAX y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)])",
            "Unsupported having modifier in the aggregate function variance.",
        ),
    ]);
    assert!(
        resolved(
            "SELECT ANY_VALUE(x HAVING MAX y), ANY_VALUE(x HAVING MIN y) \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])"
        )
        .contains("HAVING MAX")
    );
    assert_eq!(
        err("SELECT SAFE.SUM(x HAVING MAX y) \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])")
        .message(),
        "SAFE is unsupported with aggregate function sum"
    );
    assert_eq!(
        err("SELECT COUNT(DISTINCT [x] HAVING MAX y) \
             FROM UNNEST([STRUCT(1 AS x, 2 AS y)])")
        .message(),
        "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY"
    );
}

#[test]
fn a_named_argument_lands_in_the_slot_the_registry_names_and_the_rest_take_defaults() {
    assert!(
        resolved("SELECT EDIT_DISTANCE('a', 'b', max_distance => 1)").contains(
            "edit_distance(Literal(String(\"a\")) [STRING], Literal(String(\"b\")) [STRING], \
             Literal(Int64(1)) [INT64]) [INT64]"
        )
    );
    assert!(resolved("SELECT EDIT_DISTANCE('a', 'b')").contains(
        "edit_distance(Literal(String(\"a\")) [STRING], Literal(String(\"b\")) [STRING]) [INT64]"
    ));
    assert!(resolved("SELECT CONTAINS_SUBSTR('abc', 'b')").contains(
        "contains_substr(Literal(String(\"abc\")) [STRING], Literal(String(\"b\")) [STRING], \
             Literal(String(\"JSON_VALUES\")) [STRING]) [BOOL]"
    ));
}

#[test]
fn argument_values_resolve_before_their_names_are_refused() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "real_bigquery dry runs, 2026-10-14",
    );
}

#[test]
fn a_user_defined_call_checks_names_then_arity_before_refusing_misplaced_names() {
    let pair = bigquerysql::UserDefinedArgumentInfo {
        name: Some("x".to_string()),
        ty: bigquerysql::UserDefinedArgumentType::Concrete(Type::Int64),
        cardinality: bigquerysql::ArgumentCardinality::Required,
        is_not_aggregate: false,
    };
    let catalog = SimpleCatalog::new().with_function(StubFunction::new(
        ["sq_scratch", "sq_w2_named_pair_20261014"],
        vec![bigquerysql::UserDefinedFunctionSignature {
            arguments: vec![
                pair.clone(),
                bigquerysql::UserDefinedArgumentInfo {
                    name: Some("y".to_string()),
                    ..pair
                },
            ],
            result_type: Type::Int64,
        }],
    ));
    let listing = |argument_types: &str, signature: &str, reason: &str| {
        format!(
            "No matching signature for function sq_scratch.sq_w2_named_pair_20261014\n  \
             Argument types: {argument_types}\n  \
             Signature: sq_scratch.sq_w2_named_pair_20261014({signature})\n    \
             {reason} at [1:8]"
        )
    };
    let named = "[x=>]INT64, [y=>]INT64";
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, w => 2, 3)",
                listing(
                    "x => INT64, w => INT64, INT64",
                    named,
                    "Named argument `w` does not exist in signature",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, y => 2, 3)",
                listing(
                    "x => INT64, y => INT64, INT64",
                    named,
                    "Signature accepts at most 2 arguments, found 3 arguments",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(1, y => 2, y => 3)",
                listing(
                    "INT64, y => INT64, y => INT64",
                    named,
                    "Signature accepts at most 2 arguments, found 3 arguments",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1)",
                listing(
                    "x => INT64",
                    named,
                    "Signature requires at least 2 arguments, found 1 argument",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(1, 2, 3)",
                listing(
                    "INT64, INT64, INT64",
                    "INT64, INT64",
                    "Signature accepts at most 2 arguments, found 3 arguments",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(y => 1, x => 'a')",
                listing(
                    "y => INT64, x => STRING",
                    named,
                    "Named argument `x`: Unable to coerce type STRING to expected type INT64",
                )
                .as_str(),
            ),
            (
                "SELECT sq_scratch.sq_w2_named_pair_20261014(1, x => 2)",
                listing(
                    "INT64, x => INT64",
                    named,
                    "Named argument `x` duplicates positional argument 1, which also provides `x`",
                )
                .as_str(),
            ),
        ],
        "real_bigquery dry runs against a persistent SQL UDF, 2026-10-14",
        reply::service,
    );
    for misplaced in [
        "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, 2)",
        "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, x => 2)",
    ] {
        let error = analyze(misplaced, &catalog).expect_err("BigQuery refuses the misplaced name");
        assert!(
            matches!(error, Error::Unsupported { .. }),
            "BigQuery names the routine's function group, which differs by language \
             (Lazy_resolution_function:sq_scratch.sq_w2_named_pair_20261014, js:js_pair, \
             Templated_SQL_Function:tmpl_pair) and is not in the catalog, for `{misplaced}`: \
             {error:?}"
        );
    }
}

#[test]
fn a_user_defined_signature_keeps_the_selected_overloads_names_and_cardinalities() {
    use bigquerysql::{
        ArgumentCardinality as C, UserDefinedArgumentInfo as A, UserDefinedArgumentType,
        resolved as r,
    };

    let parameter = |name: &str, ty, cardinality| A {
        name: Some(name.to_owned()),
        ty: UserDefinedArgumentType::Concrete(ty),
        cardinality,
        is_not_aggregate: false,
    };
    let catalog = SimpleCatalog::new().with_function(StubFunction::new(
        ["named_overloads"],
        vec![
            bigquerysql::UserDefinedFunctionSignature {
                arguments: vec![
                    parameter("integer_value", Type::Int64, C::Required),
                    parameter("suffix", Type::String, C::Optional),
                ],
                result_type: Type::Int64,
            },
            bigquerysql::UserDefinedFunctionSignature {
                arguments: vec![
                    parameter("string_value", Type::String, C::Required),
                    parameter("tail", Type::String, C::Repeated),
                ],
                result_type: Type::String,
            },
        ],
    ));
    for (sql, expected) in [
        (
            "SELECT named_overloads(1)",
            vec![
                ("integer_value", C::Required, 1),
                ("suffix", C::Optional, 0),
            ],
        ),
        (
            "SELECT named_overloads(1, 'x')",
            vec![
                ("integer_value", C::Required, 1),
                ("suffix", C::Optional, 1),
            ],
        ),
        (
            "SELECT named_overloads('x', 'y', 'z')",
            vec![("string_value", C::Required, 1), ("tail", C::Repeated, 2)],
        ),
    ] {
        let statement = analyze(sql, &catalog).unwrap().into_statement();
        let r::Statement::Query(query) = statement else {
            panic!("expected a query")
        };
        let r::Scan::Project(project) = query.query else {
            panic!("expected a projection")
        };
        let r::Expr::FunctionCall {
            signature, args, ..
        } = &project.exprs[0].expr
        else {
            panic!("expected a function call")
        };
        let arguments = signature.arguments(args);
        assert_eq!(
            arguments
                .iter()
                .map(|argument| (
                    argument.name().unwrap(),
                    argument.cardinality,
                    argument.occurrences
                ))
                .collect::<Vec<_>>(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn signature_argument_names_compare_by_content_and_distinguish_absence_from_empty() {
    use bigquerysql::resolved::SignatureArgument;

    let borrowed = SignatureArgument::required(Type::String).named(Some("shared_name"));
    let owned =
        SignatureArgument::required(Type::String).named_owned(Some("shared_name".to_owned()));
    assert_eq!(borrowed, owned);
    assert_eq!(borrowed.name(), Some("shared_name"));
    assert_eq!(owned.name(), borrowed.name());
    let absent = SignatureArgument::required(Type::String);
    let empty = SignatureArgument::required(Type::String).named_owned(Some(String::new()));
    assert_eq!(absent.name(), None);
    assert_eq!(empty.name(), Some(""));
    assert_ne!(absent, empty);
    assert_eq!(
        empty,
        SignatureArgument::required(Type::String).named(Some(""))
    );
}

#[test]
fn sql_annotation_refusals_use_body_parameter_metadata_and_leave_generic_catalog_calls_alone() {
    use bigquerysql::{
        ArgumentCardinality, FunctionKind, ResolvedFunctionBody, UserDefinedArgumentInfo,
        UserDefinedArgumentType, UserDefinedFunction, UserDefinedFunctionSignature, resolved as r,
    };

    #[derive(Debug)]
    struct SqlBody {
        function: StubFunction,
        body: r::Expr,
        parameter_name: Option<&'static str>,
    }
    impl UserDefinedFunction for SqlBody {
        fn resolved_body(&self) -> Option<ResolvedFunctionBody<'_>> {
            Some(ResolvedFunctionBody {
                expr: &self.body,
                aggregate_expression_list: &[],
            })
        }
        fn sql_parameter_name(&self, _index: usize) -> Option<&str> {
            self.parameter_name
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn name_path(&self) -> &[String] {
            self.function.name_path()
        }
        fn kind(&self) -> FunctionKind {
            FunctionKind::Scalar
        }
        fn signatures(&self) -> &[UserDefinedFunctionSignature] {
            self.function.signatures()
        }
    }
    let function = || {
        StubFunction::new(
            ["body_sql"],
            vec![UserDefinedFunctionSignature {
                arguments: vec![UserDefinedArgumentInfo {
                    name: Some("signature_name".to_owned()),
                    ty: UserDefinedArgumentType::Concrete(Type::String),
                    cardinality: ArgumentCardinality::Required,
                    is_not_aggregate: false,
                }],
                result_type: Type::String,
            }],
        )
    };
    let sql = "SELECT body_sql(signature_name => COLLATE('x', 'und:ci'))";
    let generic = SimpleCatalog::new().with_function(function());
    assert!(analyze(sql, &generic).is_ok());
    for parameter_name in [Some("body_parameter"), None] {
        let catalog = SimpleCatalog::new().with_function(SqlBody {
            function: function(),
            body: r::Expr::Literal {
                value: r::Value::String("constant".to_owned()),
                ty: Type::String,
                has_explicit_type: false,
                float_literal_id: Default::default(),
            },
            parameter_name,
        });
        assert!(analyze("SELECT body_sql('x')", &catalog).is_ok());
        let error =
            analyze(sql, &catalog).expect_err("a SQL-body argument cannot carry annotations");
        match parameter_name {
            Some(_) => {
                assert_eq!(
                    error.message(),
                    "Annotations on arguments of SQL functions are not supported, but found \
                     annotations on argument body_parameter"
                );
                assert_eq!(
                    error.span().map(|span| span.start),
                    sql.find("signature_name")
                );
            }
            None => assert!(matches!(error, Error::Unsupported { .. })),
        }
    }
}

#[test]
fn min_and_max_spell_an_unorderable_argument_with_debug_string() {
    assert_analysis_messages(&[
        (
            "SELECT MIN(s) FROM (SELECT STRUCT(1.0 AS a) AS s)",
            "MIN is not defined for arguments of type STRUCT<a DOUBLE>",
        ),
        (
            "SELECT MIN(s) FROM (SELECT STRUCT(1 AS `a b`) AS s)",
            "MIN is not defined for arguments of type STRUCT<`a b` INT64>",
        ),
        (
            "SELECT MIN(x) FROM (SELECT [1.5] AS x)",
            "MIN is not defined for arguments of type ARRAY<DOUBLE>",
        ),
        (
            "SELECT MAX(x) FROM (SELECT [1] AS x)",
            "MAX is not defined for arguments of type ARRAY<INT64>",
        ),
        (
            "SELECT MIN([]) FROM (SELECT 1 AS x)",
            "MIN is not defined for arguments of type empty array",
        ),
        (
            "SELECT MAX([]) FROM (SELECT 1 AS x)",
            "MAX is not defined for arguments of type empty array",
        ),
    ]);
}

#[test]
fn coalesce_with_no_arguments_has_no_type_to_return() {
    let e = err("SELECT COALESCE()");
    assert!(
        matches!(&e, Error::Analysis { kind, message, .. }
            if *kind == AnalysisKind::NoMatchingSignature
                && message
                    == "No matching signature for function COALESCE with no arguments\n  \
                        Signature: COALESCE([T1, ...])\n    \
                        Unable to determine type for function return type of kind T1"),
        "{e:?}"
    );
    assert!(resolved("SELECT COALESCE(NULL)").contains("coalesce(Literal(Null) [INT64]) [INT64]"));
}

#[test]
fn in_subquery_compares_the_two_types_with_equivalent_not_equals() {
    let renamed = resolved("SELECT STRUCT(1 AS a) IN (SELECT STRUCT(1 AS b))");
    assert!(
        renamed.contains(
            "Cast(ColumnRef($expr_subquery.$col1#1) [STRUCT<b INT64>]) [STRUCT<a INT64>]"
        )
    );
    let equal = resolved("SELECT STRUCT(1 AS a) IN (SELECT STRUCT(1 AS a))");
    assert!(!equal.contains("in_subquery_cast"), "{equal}");
    let e = err("SELECT 'a' IN (SELECT 1)");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Cannot execute IN subquery with uncomparable types STRING and INT64"),
        "{e:?}"
    );
}

#[test]
fn an_array_position_coerces_to_int64_rather_than_having_to_be_one() {
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![
            Column::new("i32", Type::Int32),
            Column::new("u32", Type::Uint32),
            Column::new("s", Type::String),
        ],
    ));
    let analyze = |sql: &str| analyze(sql, &narrow);
    for column in ["i32", "u32"] {
        let dump = analyze(&format!("SELECT [1,2][OFFSET({column})] FROM narrow"))
            .unwrap_or_else(|e| panic!("{column}: {e:?}"))
            .into_statement()
            .debug_string();
        assert!(dump.contains("$array_at_offset("), "{column}: {dump}");
        assert!(dump.contains("Cast(ColumnRef(narrow."), "{column}: {dump}");
    }
    let e = analyze("SELECT [1,2][OFFSET(s)] FROM narrow").unwrap_err();
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Array position in [] must be coercible to INT64 type, but has type STRING"),
        "{e:?}"
    );
}

#[test]
fn octet_length_is_byte_lengths_unconditional_alias() {
    assert!(
        resolved("SELECT OCTET_LENGTH(label), OCTET_LENGTH(b'ab') FROM t")
            .contains("byte_length(ColumnRef(t.label#2) [STRING]) [INT64]")
    );
}

#[test]
fn an_aliased_builtin_reports_the_written_name_in_its_rejection() {
    assert_analysis_messages(&[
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
    ]);
    for (sql, reported) in [
        ("SELECT CEILING('a')", "CEILING"),
        ("SELECT POWER('a','b')", "POWER"),
        ("SELECT LeNgTh(TRUE)", "LENGTH"),
    ] {
        let e = err(sql);
        let Error::Analysis { message, .. } = &e else {
            panic!("{sql}: {e:?}");
        };
        assert!(
            message.starts_with(&format!("No matching signature for function {reported}\n")),
            "{sql}: {message}"
        );
        assert!(
            message.contains(&format!("\n  Signature: {reported}(")),
            "{sql}: {message}"
        );
    }
}

#[test]
fn a_chained_call_resolves_to_the_tree_its_ordinary_spelling_would() {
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
        assert_eq!(
            resolved(chained),
            resolved(ordinary),
            "`{chained}` puts its base expression in the call's first argument slot, so it \
             resolves to exactly the tree `{ordinary}` does — the chained spelling survives \
             only in error messages",
        );
    }
}

#[test]
fn a_chained_calls_rejections_name_the_function_and_not_the_base() {
    assert_upstream_replies_with_evidence(
        &[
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
        ],
        "every one of these is the live service's own reply, dry-run against \
         bigquerytest-503519 on 2026-08-02 (the two-name `Key.sqrt()` as `SELECT key.sqrt() \
         FROM (SELECT 1 AS key)`, and `(Key).sum(...)` over an UNNEST). A chained call's \
         errors are positioned at the function name rather than at the base",
    );
}

#[test]
fn the_chained_input_is_named_in_the_argument_list_only_where_the_call_is_chained() {
    assert_eq!(
        err("SELECT (Key).sum(1) OVER () FROM KeyValue")
            .upstream_string()
            .lines()
            .nth(1)
            .expect("the message lists the argument types on its second line"),
        "  Argument types: INT64, INT64",
        "an analytic call reaches the matcher without its function-call node, so the OVER spelling \
         carries no chained-input note — measured on the service too",
    );
}

#[test]
fn a_chained_grouping_call_still_answers_with_its_bases_error_first() {
    assert_eq!(
        err("SELECT (Key).safe.grouping() FROM KeyValue GROUP BY Key").upstream_string(),
        "ERROR: Cannot access field safe on a value with type INT64 [at 1:14]",
        "the base's own error is preferred, and the `.(safe.grouping)()` suggestion is suppressed \
         because looking that name up as this call's function raises the same chained refusal. \
         `SELECT (x).SAFE.GROUPING() FROM UNNEST([1,2,3]) AS x GROUP BY x` dry-runs to `Cannot \
         access field SAFE on a value with type INT64 at [1:12]` against bigquerytest-503519 \
         (2026-08-02)",
    );
}

#[test]
fn a_struct_argument_coerces_field_by_field_to_a_fixed_struct_parameter() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "real_bigquery dry runs, 2026-10-14: an untyped NULL field coerces to the parameter's \
         field type, so the object-reference and image calls match and the key-chain calls get \
         past signature matching to their direct-output refusal",
    );
}
