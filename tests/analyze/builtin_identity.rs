use super::udf_stub::StubFunction;
use std::sync::Arc;

use bigquerysql::analyze;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::resolved::{self, ErrorMode};
use bigquerysql::{
    AnalysisKind, Catalog, Column, ErrorKind, SimpleCatalog, SimpleTable, Type,
    catalog::{
        UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunction,
        UserDefinedFunctionSignature,
    },
    resolved::{ArgumentCardinality as Cardinality, BuiltinFunction, Function, FunctionKind},
    types::StructField,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallNodeKind {
    Scalar,
    Aggregate,
    Analytic,
}

#[derive(Debug, Clone, PartialEq)]
struct Call {
    function: Function,
    node_kind: CallNodeKind,
    error_mode: ErrorMode,
    argument_count: usize,
    signature: Vec<resolved::SignatureArgument>,
}

fn calls(sql: &str) -> Vec<Call> {
    calls_with(sql, &SimpleCatalog::new())
}

fn calls_with(sql: &str, catalog: &impl Catalog) -> Vec<Call> {
    let statement = analyze(sql, catalog)
        .unwrap_or_else(|error| panic!("`{sql}` should analyze: {error:?}"))
        .into_statement();

    statement
        .descendants()
        .filter_map(Node::as_expr)
        .filter_map(|expr| match expr {
            resolved::Expr::FunctionCall {
                function,
                args,
                error_mode,
                signature,
                ..
            } => Some(Call {
                function: function.clone(),
                node_kind: CallNodeKind::Scalar,
                error_mode: *error_mode,
                argument_count: args.len(),
                signature: signature.arguments(args),
            }),
            resolved::Expr::AggregateFunctionCall(call) => Some(Call {
                function: call.function.clone(),
                node_kind: CallNodeKind::Aggregate,
                error_mode: call.error_mode,
                argument_count: call.args.len(),
                signature: call.signature.arguments(&call.args),
            }),
            resolved::Expr::AnalyticFunctionCall(call) => Some(Call {
                function: call.function.clone(),
                node_kind: CallNodeKind::Analytic,
                error_mode: call.error_mode,
                argument_count: call.args.len(),
                signature: call.signature.arguments(&call.args),
            }),
            _ => None,
        })
        .collect()
}

fn builtin(name: &str) -> BuiltinFunction {
    BuiltinFunction::lookup(&[name]).unwrap_or_else(|| panic!("builtin `{name}` is catalogued"))
}

fn only_call(sql: &str) -> Call {
    let calls = calls(sql);
    let [call] = calls.as_slice() else {
        panic!("`{sql}` should contain exactly one resolved call, got {calls:?}");
    };
    call.clone()
}

fn only_builtin_call(sql: &str) -> (BuiltinFunction, CallNodeKind, ErrorMode) {
    let call = only_call(sql);
    let Function::Builtin(function) = call.function else {
        panic!("`{sql}` resolved as a user-defined function");
    };
    (function, call.node_kind, call.error_mode)
}

#[test]
fn aliases_and_case_resolve_to_one_typed_builtin_identity() {
    for (sql, catalog_name) in [
        ("SELECT PoWeR(2.0, 3.0)", "pow"),
        ("SELECT CEILING(2.0)", "ceil"),
        ("SELECT Character_Length('abc')", "char_length"),
    ] {
        let (resolved, kind, mode) = only_builtin_call(sql);
        assert_eq!(resolved, builtin(catalog_name), "{sql}");
        assert_eq!(resolved.name(), catalog_name, "{sql}");
        assert_eq!(kind, CallNodeKind::Scalar, "{sql}");
        assert_eq!(mode, ErrorMode::DefaultErrorMode, "{sql}");
    }

    assert_eq!(builtin("POWER"), builtin("pow"));
    assert_eq!(builtin("ceiling"), builtin("ceil"));
    assert_eq!(builtin("character_length"), builtin("char_length"));
}

#[test]
fn safe_changes_error_mode_without_changing_builtin_identity() {
    let (plain, plain_kind, plain_mode) = only_builtin_call("SELECT POWER(2.0, 3.0)");
    let (safe, safe_kind, safe_mode) = only_builtin_call("SELECT SAFE.POWER(2.0, 3.0)");

    assert_eq!(plain, builtin("pow"));
    assert_eq!(safe, plain);
    assert_eq!(safe_kind, plain_kind);
    assert_eq!(plain_mode, ErrorMode::DefaultErrorMode);
    assert_eq!(safe_mode, ErrorMode::SafeErrorMode);
}

fn udf(
    name_path: &[&str],
    arguments: Vec<(&str, Type, Cardinality)>,
    result_type: Type,
) -> StubFunction {
    StubFunction::new(
        name_path.iter().copied(),
        vec![UserDefinedFunctionSignature {
            arguments: arguments
                .into_iter()
                .map(|(name, ty, cardinality)| UserDefinedArgumentInfo {
                    name: Some(name.into()),
                    ty: UserDefinedArgumentType::Concrete(ty),
                    cardinality,
                    is_not_aggregate: false,
                })
                .collect(),
            result_type,
        }],
    )
}

fn test_udf() -> StubFunction {
    udf(
        &["project", "dataset", "twice"],
        vec![("x", Type::Int64, Cardinality::Required)],
        Type::Int64,
    )
}

fn unary_udf(name_path: &[&str], ty: Type) -> StubFunction {
    udf(
        name_path,
        vec![("x", ty.clone(), Cardinality::Required)],
        ty,
    )
}

fn udf_call_args<'a>(
    statement: &'a resolved::Statement,
    expected: &Arc<dyn UserDefinedFunction>,
) -> &'a [resolved::Expr] {
    statement
        .descendants()
        .filter_map(Node::as_expr)
        .find_map(|expr| match expr {
            resolved::Expr::FunctionCall {
                function: Function::UserDefined(function),
                args,
                ..
            } if Arc::ptr_eq(function, expected) => Some(args.as_slice()),
            _ => None,
        })
        .expect("the accepted query should retain the catalog UDF call")
}

#[test]
fn user_defined_function_equality_is_catalog_handle_identity() {
    let handle: Arc<dyn UserDefinedFunction> = Arc::new(test_udf());
    let same = Function::UserDefined(Arc::clone(&handle));
    let clone = same.clone();
    let lookalike = Function::UserDefined(Arc::new(test_udf()));

    assert_eq!(same, clone);
    assert_ne!(same, lookalike, "equal metadata is not catalog identity");
    assert_ne!(same, Function::Builtin(builtin("abs")));
    assert_eq!(same.name(), "project.dataset.twice");
    assert_eq!(same.kind(), FunctionKind::Scalar);
    assert_eq!(
        handle.signatures()[0].arguments[0].name.as_deref(),
        Some("x")
    );
}

#[test]
fn a_catalog_udf_resolves_to_its_handle_after_builtin_lookup_however_it_is_written() {
    let handle: Arc<dyn UserDefinedFunction> = Arc::new(test_udf());
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&handle));

    for sql in [
        "SELECT project.dataset.twice(21)",
        "SELECT PrOjEcT.DATASET.TWICE(21)",
        "SELECT `project.dataset.twice`(21)",
    ] {
        let calls = calls_with(sql, &catalog);
        let [call] = calls.as_slice() else {
            panic!("`{sql}` should contain exactly one call: {calls:?}");
        };
        assert_eq!(call.node_kind, CallNodeKind::Scalar);
        assert_eq!(call.error_mode, ErrorMode::DefaultErrorMode);
        assert_eq!(
            call.function,
            Function::UserDefined(Arc::clone(&handle)),
            "the resolved call keeps the catalog's Arc identity",
        );
    }

    let unqualified: Arc<dyn UserDefinedFunction> = Arc::new(test_udf().renamed(["twice"]));
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&unqualified));
    let calls = calls_with("SELECT twice(21)", &catalog);
    let [call] = calls.as_slice() else {
        panic!("a one-part catalog function name should resolve to one call: {calls:?}");
    };
    assert_eq!(
        call.function,
        Function::UserDefined(Arc::clone(&unqualified)),
        "`CREATE TEMP FUNCTION fn_on_bool(x BOOL) AS (x); SELECT fn_on_bool(true);` was \
         accepted outright on a dry run of 2026-08-10",
    );

    let mut catalog = SimpleCatalog::new();
    catalog.add_function(test_udf().renamed(["net", "ip_from_string"]));
    let error = analyze("SELECT NET.IP_FROM_STRING(1)", &catalog)
        .expect_err("the qualified builtin outranks a same-named catalog UDF");
    assert_eq!(error.kind(), ErrorKind::Analysis);
    assert!(
        error.message().starts_with(
            "No matching signature for function NET.IP_FROM_STRING\n  \
                          Argument types: INT64"
        ),
        "{error:?}",
    );

    let catalog = SimpleCatalog::new().with_function(test_udf().renamed(["abs"]));
    let shadowed = calls_with("SELECT abs(21)", &catalog);
    let [shadowed] = shadowed.as_slice() else {
        panic!("the builtin call is the only one: {shadowed:?}");
    };
    assert_eq!(
        shadowed.function,
        Function::Builtin(builtin("abs")),
        "the builtin outranks a one-part catalog name; `CREATE TEMP FUNCTION abs(x STRING) \
         AS (x); SELECT abs('a');` is refused at creation with `User-defined function name \
         'abs' conflicts with a reserved built-in function name` (dry run 2026-08-10)",
    );

    let error = analyze("SELECT missing_dataset.missing_function(21)", &catalog)
        .expect_err("both catalogs know that this qualified function is absent");
    assert_eq!(error.kind(), ErrorKind::Analysis);
    assert_eq!(
        error.message(),
        "Function not found: missing_dataset.missing_function",
    );
}

#[test]
fn a_udf_struct_parameter_of_another_arity_refuses_the_call_rather_than_zipping_it() {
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
        catalog.add_function_handle(Arc::new(udf(
            &["dataset", name],
            vec![("x", struct_of(arity), Cardinality::Required)],
            Type::Int64,
        )));
    }
    catalog.add_table(SimpleTable::new(
        "t",
        vec![
            Column::new("a", Type::Int64),
            Column::new("b", Type::Int64),
            Column::new("c", Type::Int64),
        ],
    ));

    for (sql, refusal, service_reply) in [
        (
            "SELECT dataset.widen(STRUCT(a, b)) FROM t",
            "No matching signature for function dataset.widen\n  Argument types: STRUCT<a INT64, \
             b INT64>\n  Signature: dataset.widen(STRUCT<f0 INT64, f1 INT64, f2 INT64>)\n    \
             Argument 1: Unable to coerce type STRUCT<a INT64, b INT64> to expected type \
             STRUCT<f0 INT64, f1 INT64, f2 INT64>",
            "No matching signature for function widen\n  Argument types: STRUCT<INT64, INT64>\n  \
             Signature: widen(STRUCT<f0 INT64, f1 INT64, f2 INT64>)\n    Argument 1: Unable to \
             coerce type STRUCT<INT64, INT64> to expected type STRUCT<f0 INT64, f1 INT64, f2 \
             INT64> at [1:83]",
        ),
        (
            "SELECT dataset.narrow(STRUCT(a, b, c)) FROM t",
            "No matching signature for function dataset.narrow\n  Argument types: STRUCT<a INT64, \
             b INT64, c INT64>\n  Signature: dataset.narrow(STRUCT<f0 INT64, f1 INT64>)\n    \
             Argument 1: Unable to coerce type STRUCT<a INT64, b INT64, c INT64> to expected type \
             STRUCT<f0 INT64, f1 INT64>",
            "No matching signature for function narrow\n  Argument types: STRUCT<INT64, INT64, \
             INT64>\n  Signature: narrow(STRUCT<f0 INT64, f1 INT64>)\n    Argument 1: Unable to \
             coerce type STRUCT<INT64, INT64, INT64> to expected type STRUCT<f0 INT64, f1 INT64> \
             at [1:74]",
        ),
    ] {
        let error = analyze(sql, &catalog)
            .err()
            .unwrap_or_else(|| panic!("`{sql}` should be refused"));
        assert_eq!(
            error.message(),
            refusal,
            "`{sql}` must not zip the constructor's fields against the parameter's; the \
             service answers this to a CREATE TEMP FUNCTION of the same signature (dry run \
             2026-08-03), naming that temporary routine and a struct argument whose fields \
             the recorded query left anonymous:\n{service_reply}",
        );
    }

    for sql in [
        "SELECT dataset.narrow(STRUCT(a, b)) FROM t",
        "SELECT dataset.widen(STRUCT(a, b, c)) FROM t",
    ] {
        assert!(
            analyze(sql, &catalog).is_ok(),
            "`{sql}` is the control that makes the two refusals above evidence about arity \
             rather than about STRUCT arguments never reaching a UDF at all",
        );
    }
}

#[test]
fn udf_arguments_must_implicitly_coerce_before_the_tree_adds_a_cast() {
    let date: Arc<dyn UserDefinedFunction> =
        Arc::new(unary_udf(&["dataset", "as_date"], Type::Date));
    let numeric: Arc<dyn UserDefinedFunction> =
        Arc::new(unary_udf(&["dataset", "as_numeric"], Type::Numeric));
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

    let literal = analyze("SELECT dataset.as_date('2024-01-02')", &catalog)
        .expect("the service accepts an untyped STRING literal for a DATE UDF parameter")
        .into_statement();
    assert_eq!(resolved::validate::validate(&literal), Vec::new());
    assert!(
        matches!(
            udf_call_args(&literal, &date),
            [resolved::Expr::Literal {
                value: resolved::Value::Date(19_724),
                ty: Type::Date,
                has_explicit_type: false,
                ..
            }]
        ),
        "the STRING literal is converted to a DATE literal rather than wrapped in a Cast",
    );

    let nonliteral = analyze("SELECT dataset.as_numeric(n) FROM coercions", &catalog)
        .expect("INT64 columns implicitly coerce to a NUMERIC UDF parameter")
        .into_statement();
    assert_eq!(resolved::validate::validate(&nonliteral), Vec::new());
    let nonliteral_args = udf_call_args(&nonliteral, &numeric);
    assert!(
        matches!(
            nonliteral_args,
            [resolved::Expr::Cast {
                collation: _,
                expr,
                ty: Type::Numeric,
                return_null_on_error: false,
                format: None,
            }] if matches!(
                expr.as_ref(),
                resolved::Expr::ColumnRef { column, .. }
                    if column.name.as_ref() == "n" && column.ty == Type::Int64
            )
        ),
        "the implicit Cast should wrap the original INT64 column: {nonliteral_args:?}",
    );

    let sql = "SELECT dataset.as_date(s) FROM coercions";
    let error = analyze(sql, &catalog)
        .err()
        .unwrap_or_else(|| panic!("`{sql}` should reject a non-coercible column"));
    assert_eq!(error.kind(), ErrorKind::Analysis);
    assert_eq!(
        error.message(),
        "No matching signature for function dataset.as_date\n  Argument types: STRING\n  \
         Signature: dataset.as_date(DATE)\n    Argument 1: Unable to coerce type STRING to \
         expected type DATE",
        "real BigQuery answered `CREATE TEMP FUNCTION f(x DATE) AS (x); SELECT f(s) FROM \
         UNNEST([STRUCT('2024-01-02' AS s)])` on 2026-08-08 with:\nNo matching signature for \
         function f\n  Argument types: STRING\n  Signature: f(DATE)\n    Argument 1: Unable to \
         coerce type STRING to expected type DATE at [1:47]",
    );
}

#[test]
fn udf_signatures_preserve_optional_and_repeated_cardinality() {
    let optional: Arc<dyn UserDefinedFunction> = Arc::new(udf(
        &["dataset", "optional"],
        vec![
            ("x", Type::Int64, Cardinality::Required),
            ("label", Type::String, Cardinality::Optional),
        ],
        Type::Bool,
    ));
    let repeated: Arc<dyn UserDefinedFunction> = Arc::new(udf(
        &["dataset", "variadic"],
        vec![
            ("first", Type::Int64, Cardinality::Required),
            ("rest", Type::Int64, Cardinality::Repeated),
        ],
        Type::Int64,
    ));
    let mut catalog = SimpleCatalog::new();
    catalog.add_function_handle(Arc::clone(&optional));
    catalog.add_function_handle(Arc::clone(&repeated));

    let optional_call = calls_with("SELECT dataset.optional(1)", &catalog);
    let [optional_call] = optional_call.as_slice() else {
        panic!("optional UDF should produce one call: {optional_call:?}");
    };
    assert_eq!(
        optional_call.function,
        Function::UserDefined(Arc::clone(&optional)),
    );
    assert_eq!(optional_call.argument_count, 1);
    assert_eq!(
        optional_call.signature,
        [
            resolved::SignatureArgument::required(Type::Int64).named(Some("x")),
            resolved::SignatureArgument::optional(Type::String, 0).named(Some("label")),
        ],
        "an unsupplied optional stays in the concrete signature with zero occurrences, \
         printed upstream as `optional(0) STRING label`",
    );

    let repeated_call = calls_with("SELECT dataset.variadic(1, 2, 3)", &catalog);
    let [repeated_call] = repeated_call.as_slice() else {
        panic!("repeated UDF should produce one call: {repeated_call:?}");
    };
    assert_eq!(
        repeated_call.function,
        Function::UserDefined(Arc::clone(&repeated)),
    );
    assert_eq!(repeated_call.argument_count, 3);
    assert_eq!(
        repeated_call.signature,
        [
            resolved::SignatureArgument::required(Type::Int64).named(Some("first")),
            resolved::SignatureArgument::repeated(Type::Int64, 2).named(Some("rest")),
        ],
        "the repeated tail took two of the three arguments, printed upstream once as \
         `repeated(2) INT64 rest`",
    );
}

#[test]
fn the_catalogued_mixed_sign_rows_are_listed_and_never_matched() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "SimpleTypes",
        vec![
            Column::new("int64", Type::Int64),
            Column::new("uint64", Type::Uint64),
        ],
    ));

    for (sql, want) in [
        (
            "SELECT int64 = uint64 FROM SimpleTypes",
            "ERROR: No matching signature for operator = for argument types: INT64, UINT64\n  \
             Signature: T1 = T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, UINT64} [at 1:8]",
        ),
        (
            "SELECT int64 IS DISTINCT FROM uint64 FROM SimpleTypes",
            "ERROR: No matching signature for operator IS DISTINCT FROM\n  \
             Argument types: INT64, UINT64\n  \
             Signature: T1 IS DISTINCT FROM T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, UINT64} [at 1:8]",
        ),
        (
            "SELECT int64 BETWEEN uint64 AND uint64 FROM SimpleTypes",
            "ERROR: No matching signature for operator BETWEEN\n  \
             Argument types: INT64, UINT64, UINT64\n  \
             Signature: (T1) BETWEEN (T1) AND (T1)\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {INT64, UINT64} [at 1:14]",
        ),
    ] {
        let error = analyze(sql, &catalog)
            .expect_err("no concrete mixed-sign row is reachable in PRODUCT_EXTERNAL");
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature)
        );
        assert_eq!(
            error.upstream_string(),
            want,
            "`{sql}`: under PRODUCT_EXTERNAL, this crate's only mode, UINT64 is unsupported \
             and every signature naming one is dropped before the matcher sees it. Measured \
             2026-08-03 against `googlesql-frontend`. No BigQuery SQL reaches this — the \
             service has no UINT64 to write (`Type not found: UINT64`)",
        );
    }

    for sql in [
        "SELECT int64 IN (uint64) FROM SimpleTypes",
        "SELECT CASE int64 WHEN uint64 THEN 1 ELSE 2 END FROM SimpleTypes",
        "SELECT NULLIF(int64, uint64) FROM SimpleTypes",
        "SELECT IFNULL(int64, uint64) FROM SimpleTypes",
        "SELECT COALESCE(int64, uint64) FROM SimpleTypes",
    ] {
        let error =
            analyze(sql, &catalog).expect_err("the templated family needs a common supertype");
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::NoMatchingSignature),
            "{sql}: {}",
            error.upstream_string(),
        );
    }
}

fn argument_names(sql: &str) -> Vec<Option<String>> {
    only_call(sql)
        .signature
        .iter()
        .map(|argument| argument.name().map(str::to_owned))
        .collect()
}

#[test]
fn a_registered_argument_name_reaches_the_resolved_signature() {
    assert_eq!(
        argument_names("SELECT JSON_KEYS(JSON '{}', 1, mode => 'lax')"),
        [None, None, Some("mode")].map(|name| name.map(str::to_owned)),
        "`json_keys` registers only its third slot with a name, and a name the registry holds \
         has to survive matching to be rendered: upstream prints this signature as \
         `json_keys(JSON, optional(1) INT64, optional(1) STRING mode)`",
    );

    assert_eq!(
        argument_names("SELECT MAKE_INTERVAL(1, day => 3)"),
        [
            Some("year"),
            Some("month"),
            Some("day"),
            Some("hour"),
            Some("minute"),
            Some("second"),
        ]
        .map(|name| name.map(str::to_owned)),
        "every `make_interval` slot is named, and the name belongs to the slot rather than to \
         the call: the two the call wrote and the four it left to their defaults are named \
         alike",
    );

    assert_eq!(
        argument_names("SELECT ARRAY_SLICE([1, 2], 0, -1)"),
        [
            Some("array_to_slice"),
            Some("start_offset"),
            Some("end_offset"),
        ]
        .map(|name| name.map(str::to_owned)),
        "`array_slice`'s slots are named and all required, so the all-required shorthand \
         `CallSignature::each_argument_required` cannot stand in for them -- it stores no \
         arguments and would lose the names",
    );

    assert_eq!(
        argument_names("SELECT REGEXP_EXTRACT('abc', 'b')"),
        [None, None, None, None],
        "`regexp_extract` names no slot, so its two unwritten optionals carry no name either. \
         The optional tail is not in upstream's recordings: it is added only under \
         `FEATURE_ALLOW_REGEXP_EXTRACT_OPTIONALS` \
         (`googlesql/common/builtin_function_internal_3.cc:596`), which BigQuery has on and \
         which every `regexp_extract` recording in the pinned checkout has off -- \
         `aggregation.test:163` prints the two-slot `regexp_extract(STRING, STRING)`, and the \
         ledger row for that case is `failing wrong tree` because of it. What an unnamed \
         unsupplied optional does render as is recorded for other functions, e.g. \
         `trim(STRING, optional(0) STRING)` in `json.test:401`",
    );

    assert_eq!(
        argument_names("SELECT STARTS_WITH('abc', 'a')"),
        [None, None],
        "`starts_with` is all-required and names no slot, which is the shape \
         `CallSignature::each_argument_required` stands in for; it must keep standing in, \
         because nothing is lost by rebuilding these two from the arguments",
    );
}
