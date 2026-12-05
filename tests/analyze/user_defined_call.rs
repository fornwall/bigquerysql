use super::udf_stub::StubFunction;
use super::{ACCEPTED_OUTRIGHT, analyzed_against, assert_replies_against, message};
use bigquerysql::catalog::{
    ResolvedFunctionBody, UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunction,
    UserDefinedFunctionNameOptions, UserDefinedFunctionSignature,
};
use bigquerysql::resolved::visit::Node;
use bigquerysql::resolved::{
    self as r, ArgumentCardinality as Cardinality, BuiltinFunction, ErrorMode, Function,
    FunctionKind, SignatureArgument,
};
use bigquerysql::types::StructField;
use bigquerysql::{Catalog, Column, Error, SimpleCatalog, SimpleTable, Type, analyze};
use std::sync::Arc;

fn argument(name: &str, ty: Type, cardinality: Cardinality) -> UserDefinedArgumentInfo {
    UserDefinedArgumentInfo {
        name: Some(name.to_owned()),
        ty: UserDefinedArgumentType::Concrete(ty),
        cardinality,
        is_not_aggregate: false,
    }
}

fn udf(
    name_path: &[&str],
    arguments: Vec<UserDefinedArgumentInfo>,
    result_type: Type,
) -> StubFunction {
    StubFunction::new(
        name_path.iter().copied(),
        vec![UserDefinedFunctionSignature {
            arguments,
            result_type,
        }],
    )
}

fn twice() -> StubFunction {
    udf(
        &["project", "dataset", "twice"],
        vec![argument("x", Type::Int64, Cardinality::Required)],
        Type::Int64,
    )
}

/// The only scalar call in `sql`: its function, error mode, arguments and concrete signature.
fn only_call(
    catalog: &dyn Catalog,
    sql: &str,
) -> (Function, ErrorMode, Vec<r::Expr>, Vec<SignatureArgument>) {
    let statement = analyzed_against(catalog, sql);
    let calls: Vec<_> = Node::Statement(&statement)
        .descendants()
        .filter_map(|node| match node.as_expr()? {
            r::Expr::FunctionCall {
                function,
                args,
                error_mode,
                signature,
                ..
            } => Some((
                function.clone(),
                *error_mode,
                args.clone(),
                signature.arguments(args),
            )),
            _ => None,
        })
        .collect();
    let [call] = <[_; 1]>::try_from(calls).unwrap_or_else(|calls| {
        panic!("`{sql}` has {} scalar calls", calls.len());
    });
    call
}

#[test]
fn udf_equality_is_catalog_handle_identity() {
    let handle: Arc<dyn UserDefinedFunction> = Arc::new(twice());
    let same = Function::UserDefined(Arc::clone(&handle));
    let lookalike = Function::UserDefined(Arc::new(twice()));
    assert_eq!(same, same.clone());
    assert_ne!(same, lookalike);
    assert_ne!(
        same,
        Function::Builtin(BuiltinFunction::lookup(&["abs"]).unwrap())
    );
    assert_eq!(same.name(), "project.dataset.twice");
    assert_eq!(same.kind(), FunctionKind::Scalar);
}

#[test]
fn a_catalog_udf_resolves_after_builtin_lookup_however_written() {
    let handle: Arc<dyn UserDefinedFunction> = Arc::new(twice());
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&handle));
    for sql in [
        "SELECT project.dataset.twice(21)",
        "SELECT PrOjEcT.DATASET.TWICE(21)",
        "SELECT `project.dataset.twice`(21)",
    ] {
        let (function, error_mode, ..) = only_call(&catalog, sql);
        assert_eq!(
            function,
            Function::UserDefined(Arc::clone(&handle)),
            "for `{sql}`"
        );
        assert_eq!(error_mode, ErrorMode::DefaultErrorMode, "for `{sql}`");
    }

    let unqualified: Arc<dyn UserDefinedFunction> = Arc::new(twice().renamed(["twice"]));
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&unqualified));
    assert_eq!(
        only_call(&catalog, "SELECT twice(21)").0,
        Function::UserDefined(unqualified)
    );

    // BigQuery refuses to create a UDF named like a builtin, so a builtin always wins.
    let abs = SimpleCatalog::new().with_function(twice().renamed(["abs"]));
    assert_eq!(
        only_call(&abs, "SELECT abs(21)").0,
        Function::Builtin(BuiltinFunction::lookup(&["abs"]).unwrap())
    );
    let net = SimpleCatalog::new().with_function(twice().renamed(["net", "ip_from_string"]));
    assert_replies_against(
        &net,
        &[(
            "SELECT NET.IP_FROM_STRING(1)",
            "No matching signature for function NET.IP_FROM_STRING\n  \
             Argument types: INT64\n  \
             Signature: NET.IP_FROM_STRING(STRING)\n    \
             Argument 1: Unable to coerce type INT64 to expected type STRING",
        )],
        message,
    );
    assert_replies_against(
        &abs,
        &[(
            "SELECT missing_dataset.missing_function(21)",
            "Function not found: missing_dataset.missing_function",
        )],
        message,
    );
}

#[test]
fn a_udf_struct_parameter_of_another_arity_refuses_the_call() {
    let struct_of = |count: usize| {
        Type::Struct(Arc::new(
            (0..count)
                .map(|i| StructField {
                    name: Some(format!("f{i}")),
                    ty: Type::Int64,
                })
                .collect(),
        ))
    };
    let mut catalog = SimpleCatalog::new();
    for (name, arity) in [("widen", 3), ("narrow", 2)] {
        catalog.add_function(udf(
            &["dataset", name],
            vec![argument("x", struct_of(arity), Cardinality::Required)],
            Type::Int64,
        ));
    }
    catalog.add_table(SimpleTable::new(
        "t",
        vec![
            Column::new("a", Type::Int64),
            Column::new("b", Type::Int64),
            Column::new("c", Type::Int64),
        ],
    ));
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT dataset.widen(STRUCT(a, b)) FROM t",
                "No matching signature for function dataset.widen\n  \
                 Argument types: STRUCT<a INT64, b INT64>\n  \
                 Signature: dataset.widen(STRUCT<f0 INT64, f1 INT64, f2 INT64>)\n    \
                 Argument 1: Unable to coerce type STRUCT<a INT64, b INT64> to expected type \
                 STRUCT<f0 INT64, f1 INT64, f2 INT64>",
            ),
            (
                "SELECT dataset.narrow(STRUCT(a, b, c)) FROM t",
                "No matching signature for function dataset.narrow\n  \
                 Argument types: STRUCT<a INT64, b INT64, c INT64>\n  \
                 Signature: dataset.narrow(STRUCT<f0 INT64, f1 INT64>)\n    \
                 Argument 1: Unable to coerce type STRUCT<a INT64, b INT64, c INT64> to expected \
                 type STRUCT<f0 INT64, f1 INT64>",
            ),
            (
                "SELECT dataset.narrow(STRUCT(a, b)) FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT dataset.widen(STRUCT(a, b, c)) FROM t",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        message,
    );
}

#[test]
fn udf_arguments_coerce_implicitly_before_the_tree_adds_a_cast() {
    let date: Arc<dyn UserDefinedFunction> = Arc::new(udf(
        &["dataset", "as_date"],
        vec![argument("x", Type::Date, Cardinality::Required)],
        Type::Date,
    ));
    let numeric: Arc<dyn UserDefinedFunction> = Arc::new(udf(
        &["dataset", "as_numeric"],
        vec![argument("x", Type::Numeric, Cardinality::Required)],
        Type::Numeric,
    ));
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&date));
    catalog.add_function_handle(Arc::clone(&numeric));
    catalog.add_table(SimpleTable::new(
        "coercions",
        vec![
            Column::new("s", Type::String),
            Column::new("n", Type::Int64),
        ],
    ));

    // A STRING literal converts to a DATE literal rather than being wrapped in a Cast.
    let (function, _, args, _) = only_call(&catalog, "SELECT dataset.as_date('2024-01-02')");
    assert_eq!(function, Function::UserDefined(date));
    assert!(
        matches!(
            args.as_slice(),
            [r::Expr::Literal {
                value: r::Value::Date(19_724),
                ty: Type::Date,
                has_explicit_type: false,
                ..
            }]
        ),
        "{args:?}"
    );

    let (function, _, args, _) = only_call(&catalog, "SELECT dataset.as_numeric(n) FROM coercions");
    assert_eq!(function, Function::UserDefined(numeric));
    assert!(
        matches!(
            args.as_slice(),
            [r::Expr::Cast {
                collation: _,
                expr,
                ty: Type::Numeric,
                return_null_on_error: false,
                format: None,
            }] if matches!(
                expr.as_ref(),
                r::Expr::ColumnRef { column, .. }
                    if column.name.as_ref() == "n" && column.ty == Type::Int64
            )
        ),
        "{args:?}"
    );

    assert_replies_against(
        &catalog,
        &[(
            "SELECT dataset.as_date(s) FROM coercions",
            "No matching signature for function dataset.as_date\n  Argument types: STRING\n  \
             Signature: dataset.as_date(DATE)\n    \
             Argument 1: Unable to coerce type STRING to expected type DATE",
        )],
        message,
    );
}

#[test]
fn a_udf_call_keeps_its_overloads_names_and_cardinalities() {
    let catalog = SimpleCatalog::new().with_function(StubFunction::new(
        ["named_overloads"],
        vec![
            UserDefinedFunctionSignature {
                arguments: vec![
                    argument("integer_value", Type::Int64, Cardinality::Required),
                    argument("suffix", Type::String, Cardinality::Optional),
                ],
                result_type: Type::Int64,
            },
            UserDefinedFunctionSignature {
                arguments: vec![
                    argument("string_value", Type::String, Cardinality::Required),
                    argument("tail", Type::String, Cardinality::Repeated),
                ],
                result_type: Type::String,
            },
        ],
    ));
    let integer = || SignatureArgument::required(Type::Int64).named(Some("integer_value"));
    let suffix =
        |occurrences| SignatureArgument::optional(Type::String, occurrences).named(Some("suffix"));
    for (sql, signature) in [
        ("SELECT named_overloads(1)", [integer(), suffix(0)]),
        ("SELECT named_overloads(1, 'x')", [integer(), suffix(1)]),
        (
            "SELECT named_overloads('x', 'y', 'z')",
            [
                SignatureArgument::required(Type::String).named(Some("string_value")),
                SignatureArgument::repeated(Type::String, 2).named(Some("tail")),
            ],
        ),
    ] {
        assert_eq!(only_call(&catalog, sql).3, signature, "for `{sql}`");
    }
}

#[test]
fn signature_argument_names_compare_by_content() {
    let borrowed = SignatureArgument::required(Type::String).named(Some("shared_name"));
    let owned =
        SignatureArgument::required(Type::String).named_owned(Some("shared_name".to_owned()));
    assert_eq!(borrowed, owned);
    assert_eq!(owned.name(), Some("shared_name"));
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
fn name_options_change_only_how_diagnostics_spell_a_udf() {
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
            function: udf(
                &["MiXeD"],
                vec![
                    argument("x", Type::Int64, Cardinality::Required),
                    argument("y", Type::Int64, Cardinality::Required),
                ],
                Type::Bool,
            ),
            options: policy.map(|(upper, grouped)| UserDefinedFunctionNameOptions {
                group: "Group",
                uses_upper_case_sql_name: upper,
                sql_name_includes_group: grouped,
            }),
        });
        let mismatch = format!(
            "ERROR: No matching signature for function {header}\n  \
             Argument types: STRING, INT64\n  Signature: {signature}(INT64, INT64)\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64 [at 1:8]"
        );
        assert_replies_against(
            &catalog,
            &[
                ("SELECT MiXeD(1, 2)", ACCEPTED_OUTRIGHT),
                ("SELECT MiXeD('bad', 2)", &mismatch),
            ],
            Error::upstream_string,
        );
        let duplicate = analyze("SELECT MiXeD(x => 1, X => 2)", &catalog).unwrap_err();
        if policy.is_some() {
            assert_eq!(
                duplicate.upstream_string(),
                "ERROR: Duplicate named argument X found in call to function Group:MiXeD \
                 [at 1:22]"
            );
        } else {
            assert!(duplicate.is_unsupported(), "{duplicate:?}");
        }
    }
}

#[test]
fn a_udf_call_refuses_unknown_names_before_arity() {
    let catalog = SimpleCatalog::new().with_function(udf(
        &["sq_scratch", "sq_w2_named_pair_20261014"],
        vec![
            argument("x", Type::Int64, Cardinality::Required),
            argument("y", Type::Int64, Cardinality::Required),
        ],
        Type::Int64,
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
        Error::bigquery_string,
    );
    // BigQuery names the routine's function group, which varies by language and which the
    // catalog does not carry.
    for misplaced in [
        "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, 2)",
        "SELECT sq_scratch.sq_w2_named_pair_20261014(x => 1, x => 2)",
    ] {
        let error = analyze(misplaced, &catalog).unwrap_err();
        assert!(error.is_unsupported(), "for `{misplaced}`: {error:?}");
    }
}

#[test]
fn a_sql_udf_argument_refuses_annotations_by_its_body_parameter_name() {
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
        udf(
            &["body_sql"],
            vec![argument(
                "signature_name",
                Type::String,
                Cardinality::Required,
            )],
            Type::String,
        )
    };
    let sql = "SELECT body_sql(signature_name => COLLATE('x', 'und:ci'))";
    let generic = SimpleCatalog::new().with_function(function());
    assert_replies_against(&generic, &[(sql, ACCEPTED_OUTRIGHT)], message);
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
        assert_replies_against(
            &catalog,
            &[("SELECT body_sql('x')", ACCEPTED_OUTRIGHT)],
            message,
        );
        let error = analyze(sql, &catalog).unwrap_err();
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
            None => assert!(error.is_unsupported(), "{error:?}"),
        }
    }
}
