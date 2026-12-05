use super::upstream;

#[test]
fn aggregate_sql_declarations_retain_parameter_metadata_without_claiming_executable_bodies() {
    use bigquerysql::Catalog as _;

    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    for (name, parameters) in [
        ("SumOfAggregateArgs", vec!["agg_arg"]),
        ("UdaWithHavingMax", vec!["agg_arg", "another_agg_arg"]),
        (
            "UdaWithMultilevelAggMultiArg",
            vec!["arg1", "arg2", "arg3", "arg4"],
        ),
        ("UdaWithWhereFilterModifier", vec!["arg1", "arg2"]),
    ] {
        let function = catalog.find_function(&[name]).unwrap();
        assert!(function.is_sql_function(), "{name}");
        assert!(function.resolved_body().is_none(), "{name}");
        assert_eq!(
            (0..parameters.len())
                .map(|index| function.sql_parameter_name(index).unwrap())
                .collect::<Vec<_>>(),
            parameters,
            "a09b0bd9 sample_catalog_impl.cc SQL aggregate declaration {name}"
        );
        assert_eq!(function.sql_parameter_name(parameters.len()), None);
    }
    for name in ["sort_count", "fn_agg_string_string_collation"] {
        let function = catalog.find_function(&[name]).unwrap();
        assert!(!function.is_sql_function(), "{name}");
        assert_eq!(function.sql_parameter_name(0), None);
    }
}

#[test]
fn a_named_tail_selects_the_required_overload_without_naming_its_positional_prefix() {
    use bigquerysql::{Catalog as _, resolved as r, resolved::Function};

    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    let identity = catalog
        .find_function(&["fn_three_named_args_two_signatures"])
        .unwrap();
    for (sql, expected_name) in [
        (
            "SELECT fn_three_named_args_two_signatures('a', 'b', format_string => 'c')",
            "format_string",
        ),
        (
            "SELECT fn_three_named_args_two_signatures('a', 'b', date_string => 'c')",
            "date_string",
        ),
        (
            "SELECT FN_THREE_NAMED_ARGS_TWO_SIGNATURES('a', 'b', FORMAT_STRING => 'c')",
            "format_string",
        ),
        (
            "SELECT fn_three_named_args_two_signatures('a', 'b', 'c')",
            "format_string",
        ),
    ] {
        let statement = bigquerysql::analyze(sql, &catalog)
            .unwrap()
            .into_statement();
        super::assert_well_formed(sql, &statement);
        assert_eq!(
            bigquerysql_compliance::reference::dump::upstream_debug_string(&statement),
            format!(
                "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [BOOL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(sample_functions:fn_three_named_args_two_signatures(STRING, STRING, STRING {expected_name}) -> BOOL)
    |     +-Literal(type=STRING, value=\"a\")
    |     +-Literal(type=STRING, value=\"b\")
    |     +-Literal(type=STRING, value=\"c\")
    +-input_scan=
      +-SingleRowScan
"
            ),
            "a09b0bd9 sample_catalog_impl.cc declares both prefixes unnamed and format_string first"
        );
        let r::Statement::Query(query) = statement else {
            panic!("expected a query")
        };
        let r::Scan::Project(project) = query.query else {
            panic!("expected a projection")
        };
        let r::Expr::FunctionCall { function, .. } = &project.exprs[0].expr else {
            panic!("expected a function call")
        };
        assert_eq!(function, &Function::UserDefined(identity.clone()));
    }
}

#[test]
fn a_catalog_sql_function_renders_its_declared_names_for_positional_and_named_calls() {
    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    for sql in ["SELECT FloorDiv(6, 2)", "SELECT FloorDiv(d => 2, n => 6)"] {
        let statement = bigquerysql::analyze(sql, &catalog)
            .unwrap()
            .into_statement();
        super::assert_well_formed(sql, &statement);
        assert_eq!(
            bigquerysql_compliance::reference::dump::upstream_debug_string(&statement),
            "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(Lazy_resolution_function:FloorDiv(INT64 n, INT64 d) -> INT64)
    |     +-Literal(type=INT64, value=6)
    |     +-Literal(type=INT64, value=2)
    +-input_scan=
      +-SingleRowScan
",
            "googlesql-frontend 0.12.0 at a09b0bd9 preserves declaration order and names: {sql}",
        );
    }
}

#[test]
fn a_sql_body_argument_name_does_not_name_an_unnamed_catalog_signature() {
    let catalog = bigquerysql_compliance::reference::catalog::sample_catalog();
    let statement = bigquerysql::analyze("SELECT UnaryIncrementRefArg(1)", &catalog)
        .unwrap()
        .into_statement();
    assert!(
        bigquerysql_compliance::reference::dump::upstream_debug_string(&statement).contains(
            "FunctionCall(Lazy_resolution_function:UnaryIncrementRefArg(INT64) -> INT64)"
        ),
        "sample_catalog_impl.cc declares an unnamed INT64 signature separately from the body's a"
    );
}

#[test]
fn a_named_argument_prints_its_name_after_the_type_and_an_unnamed_one_prints_nothing() {
    assert_eq!(
        upstream("SELECT MAKE_INTERVAL(1, day => 3)"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INTERVAL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:make_interval(optional(1) INT64 year, \
optional(1) INT64 month, optional(1) INT64 day, optional(1) INT64 hour, \
optional(1) INT64 minute, optional(1) INT64 second) -> INTERVAL)
    |     +-Literal(type=INT64, value=1)
    |     +-Literal(type=INT64, value=0)
    |     +-Literal(type=INT64, value=3)
    |     +-Literal(type=INT64, value=0)
    |     +-Literal(type=INT64, value=0)
    |     +-Literal(type=INT64, value=0)
    +-input_scan=
      +-SingleRowScan
",
        "the name goes last, after the cardinality and after the type, and it belongs to the \
         slot rather than to the call: this call wrote `day` and left the other five to their \
         defaults, and all six print alike. `interval.test` records this signature verbatim",
    );

    assert_eq!(
        upstream("SELECT ARRAY_FIRST([1, 2])"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:array_first(ARRAY<INT64> input_array) -> INT64)
    |     +-Literal(type=ARRAY<INT64>, value=[1, 2])
    +-input_scan=
      +-SingleRowScan
",
        "a required slot is named too, with no cardinality word before it, which is why \
         `CallSignature::each_argument_required` may not stand in for an all-required \
         signature whose slots are named. `array_path.test` and `positional_query_params.test` \
         record this signature verbatim, and the name is positional-only: BigQuery answers \
         \"Named argument `input_array` does not exist in signature\" to \
         `SELECT ARRAY_FIRST(input_array => [1, 2])` (dry run, 2026-09-11)",
    );

    assert_eq!(
        upstream("SELECT TRIM('  abc  ')"),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [STRING]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:trim(STRING, optional(0) STRING) -> STRING)
    |     +-Literal(type=STRING, value=\"  abc  \")
    +-input_scan=
      +-SingleRowScan
",
        "a function that names no slot renders exactly as it did before names existed, \
         unsupplied optionals included: `json.test:401` records `trim(STRING, optional(0) \
         STRING)` verbatim for a one-argument TRIM, with no name and no empty name marker \
         where `make_interval` prints one",
    );
}

#[test]
fn kll_initializers_materialize_the_measured_precision_and_weight_defaults() {
    for (name, ty, values) in [
        ("init_int64", "INT64", "[1,2]"),
        ("init_float64", "DOUBLE", "[1.0,2.0]"),
    ] {
        for (arguments, precision, weight) in [
            ("u", "1000", "1"),
            ("u, 2000", "2000", "1"),
            ("u, weight => 2", "1000", "2"),
            ("u, 2000, weight => 2", "2000", "2"),
            ("u, weight => NULL", "1000", "NULL"),
        ] {
            let sql =
                format!("SELECT kll_quantiles.{name}({arguments}) FROM UNNEST({values}) AS u");
            let dump = upstream(&sql);
            let (_, call) = dump.split_once("AggregateFunctionCall(").unwrap();
            assert_eq!(
                call,
                format!(
                    "GoogleSQL:kll_quantiles.{name}({ty}, optional(1) INT64, \
                     optional(1) INT64 weight) -> BYTES)\n\
                     \x20             +-ColumnRef(type={ty}, column=$array.u#1)\n\
                     \x20             +-Literal(type=INT64, value={precision})\n\
                     \x20             +-Literal(type=INT64, value={weight})\n"
                ),
                "{sql}: native GoogleSQL a09b0bd95dd55dba9478eb8f20a3971bc9e30b70 with \
                 KLL_WEIGHTS and KLL_FLOAT64_PRIMARY_WITH_DOUBLE_ALIAS, measured 2026-10-24; \
                 BigQuery documents precision 1000 and weight 1, while an explicit NULL \
                 weight remains NULL",
            );
        }
    }
}

#[test]
fn kll_window_initializers_bind_defaults_in_the_analytic_call() {
    for (name, ty, values) in [
        ("init_int64", "INT64", "[1,2]"),
        ("init_float64", "DOUBLE", "[1.0,2.0]"),
    ] {
        for (arguments, weight) in [("u", "1"), ("u, weight => 2", "2")] {
            let sql = format!(
                "SELECT kll_quantiles.{name}({arguments}) OVER () FROM UNNEST({values}) AS u"
            );
            let dump = upstream(&sql);
            let (_, call) = dump.split_once("AnalyticFunctionCall(").unwrap();
            let indent = "                  ";
            assert_eq!(
                call,
                format!(
                    "GoogleSQL:kll_quantiles.{name}({ty}, optional(1) INT64, \
                     optional(1) INT64 weight) -> BYTES)\n\
                     {indent}+-ColumnRef(type={ty}, column=$array.u#1)\n\
                     {indent}+-Literal(type=INT64, value=1000)\n\
                     {indent}+-Literal(type=INT64, value={weight})\n\
                     {indent}+-window_frame=\n\
                     {indent}  +-WindowFrame(frame_unit=ROWS)\n\
                     {indent}    +-start_expr=\n\
                     {indent}    | +-WindowFrameExpr(boundary_type=UNBOUNDED PRECEDING)\n\
                     {indent}    +-end_expr=\n\
                     {indent}      +-WindowFrameExpr(boundary_type=UNBOUNDED FOLLOWING)\n"
                ),
                "{sql}: native GoogleSQL a09b0bd95dd55dba9478eb8f20a3971bc9e30b70 with \
                 KLL_WEIGHTS, KLL_FLOAT64_PRIMARY_WITH_DOUBLE_ALIAS and ANALYTIC_FUNCTIONS, \
                 measured 2026-10-24",
            );
        }
    }
}
