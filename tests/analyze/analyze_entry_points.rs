use super::{assert_well_formed, catalog};
use bigquerysql::ErrorKind;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{
    AnalyzeOptions, Error, QueryParameters, SimpleCatalog, Type, UndeclaredParameters, ast,
    resolved as r,
};
use bigquerysql::{
    analyze, analyze_expression, analyze_parsed, analyze_statements, analyze_with, parse,
    parse_script_statements,
};

// Pruning is unconditional, where upstream leaves it to `prune_unused_columns`.
#[test]
fn an_unreferenced_table_column_is_pruned_from_its_scan() {
    let catalog = catalog();
    let sql = "SELECT 1 AS c FROM t";
    let stmt = parse(sql).expect("parses");

    let analyzed = analyze_parsed(&stmt, sql, &catalog, &AnalyzeOptions::default())
        .expect("resolves")
        .into_statement();
    assert_well_formed(sql, &analyzed);

    assert_eq!(
        analyzed.debug_string().trim_end(),
        "\
QueryStmt
  output_columns:
    c := $query.c#3 [INT64]
  ProjectScan [$query.c#3]
    c#3 := Literal(Int64(1)) [INT64]
    TableScan(t) [] column_index_list=[]"
    );

    assert_eq!(
        analyze_parsed(&stmt, sql, &catalog, &AnalyzeOptions::default(),)
            .expect("resolves")
            .into_statement(),
        analyzed
    );
}

#[test]
fn the_three_analyze_entry_points_agree_on_the_defaults() {
    let catalog = catalog();
    let sql = "SELECT x, label FROM t WHERE x > 1 ORDER BY label LIMIT 2";

    let plain = analyze(sql, &catalog).expect("resolves");
    let with = analyze_with(sql, &catalog, &AnalyzeOptions::default()).expect("resolves");
    let from_stmt = analyze_parsed(
        &parse(sql).expect("parses"),
        sql,
        &catalog,
        &AnalyzeOptions::default(),
    )
    .expect("resolves");

    assert_eq!(plain, with);
    assert_eq!(plain, from_stmt);
}

#[test]
fn analyze_parsed_refuses_an_empty_path_expression() {
    let sql = "SELECT x";
    let mut stmt = parse(sql).expect("parses");
    let ast::StatementKind::Query(query) = &mut stmt.kind else {
        unreachable!()
    };
    let ast::QueryBody::Primary(ast::QueryPrimary::Select(select)) = &mut query.query.body else {
        unreachable!()
    };
    let ast::SelectColumn::Expr {
        expr: ast::Expr::Path(path),
        ..
    } = &mut select.select_list.items[0]
    else {
        unreachable!()
    };
    path.names.clear();

    let error = analyze_parsed(
        &stmt,
        sql,
        &SimpleCatalog::new(),
        &AnalyzeOptions::default(),
    )
    .expect_err("a malformed path must be refused");
    assert_eq!(
        error,
        Error::unsupported("an empty path expression (the grammar requires at least one name)")
    );
}

#[test]
fn analyze_parsed_locates_errors_in_the_text_it_is_given() {
    let sql = "SELECT nope FROM t";
    let stmt = parse(sql).expect("parses");

    assert_eq!(
        analyze_parsed(&stmt, sql, &catalog(), &AnalyzeOptions::default())
            .unwrap_err()
            .upstream_string(),
        "ERROR: Unrecognized name: nope [at 1:8]"
    );
    let padded = "\n\n  SELECT nope FROM t";
    let padded_stmt = parse(padded).expect("parses");
    assert_eq!(
        analyze_parsed(&padded_stmt, padded, &catalog(), &AnalyzeOptions::default(),)
            .unwrap_err()
            .upstream_string(),
        "ERROR: Unrecognized name: nope [at 3:10]"
    );
}

fn assignment_value(sql: &str) -> ast::Expr {
    let statement = parse_script_statements(sql)
        .nth(1)
        .expect("a second statement")
        .expect("parses");
    match statement.kind {
        ast::StatementKind::SingleAssignment(a) => a.value.clone(),
        other => panic!("expected SET, got {}", other.name()),
    }
}

#[test]
fn analyze_expression_locates_errors_in_the_request() {
    let sql = "DECLARE v INT64;\nSET v = nope + 1";
    let expr = assignment_value(sql);

    assert_eq!(
        bigquerysql::service::script::analyze_expression(
            &expr,
            sql,
            &catalog(),
            &AnalyzeOptions::default(),
            None,
            |_| false,
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: Unrecognized name: nope [at 2:9]"
    );
}

#[test]
fn script_evaluator_receives_assignment_coercion_once() {
    let sql = "1 + 2";
    let expr = bigquerysql::parse_expression(sql).unwrap();
    let mut calls = 0;
    let analysis = bigquerysql::service::script::analyze_expression(
        &expr,
        sql,
        &catalog(),
        &AnalyzeOptions::default(),
        Some(&Type::Float64),
        |expression| {
            calls += 1;
            assert_eq!(expression.ty(), &Type::Float64);
            true
        },
    )
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(analysis.expression().ty(), &Type::Float64);
}

#[test]
fn script_evaluator_runs_only_after_resolution_and_coercion_succeed() {
    for (sql, target) in [("missing", None), ("STRUCT(1)", Some(Type::Int64))] {
        let expr = bigquerysql::parse_expression(sql).unwrap();
        let error = bigquerysql::service::script::analyze_expression(
            &expr,
            sql,
            &catalog(),
            &AnalyzeOptions::default(),
            target.as_ref(),
            |_| panic!("evaluation must follow successful resolution and coercion"),
        )
        .unwrap_err();
        assert_ne!(error.kind(), ErrorKind::Unsupported);
    }
}

#[test]
fn analyze_expression_resolves_one_anonymous_output_column() {
    let sql = "DECLARE v INT64;\nSET v = 1 + 2";
    let expr = assignment_value(sql);

    let stmt = bigquerysql::service::script::analyze_expression(
        &expr,
        sql,
        &catalog(),
        &AnalyzeOptions::default(),
        None,
        |_| false,
    )
    .expect("resolves")
    .into_query()
    .into_statement();
    assert_well_formed(sql, &stmt);
    assert_eq!(
        stmt.debug_string().trim_end(),
        "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#1 [INT64]
  ProjectScan [$query.$col1#1]
    $col1#1 := $add(Literal(Int64(1)) [INT64], Literal(Int64(2)) [INT64]) [INT64]
    SingleRowScan"
    );
}

#[test]
fn assignment_analysis_narrows_a_nonliteral_int64_to_int32() {
    let sql = "DECLARE v INT64;\nSET v = TestConstantInt64 + 1";
    let expr = assignment_value(sql);

    let stmt = bigquerysql::service::script::analyze_expression(
        &expr,
        sql,
        &catalog(),
        &AnalyzeOptions::default(),
        Some(&Type::Int32),
        |_| false,
    )
    .expect("assignment coercion succeeds")
    .into_query()
    .into_statement();
    assert_well_formed(sql, &stmt);
    let r::Statement::Query(query) = stmt else {
        panic!("expected a query")
    };
    assert_eq!(query.output_columns[0].column.ty, Type::Int32);
    let r::Scan::Project(project) = query.query else {
        panic!("expected a project")
    };
    let [computed] = project.exprs.as_slice() else {
        panic!("expected one computed column")
    };
    let r::Expr::Cast { expr, ty, .. } = &computed.expr else {
        panic!("expected an assignment cast")
    };
    assert_eq!(expr.ty(), &Type::Int64);
    assert_eq!(ty, &Type::Int32);
}

#[test]
fn standalone_assignment_infers_parameters_before_finishing_analysis() {
    let sql = "@value";
    let parsed = bigquerysql::parse_expression(sql).expect("parses");
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::undeclared_named([] as [(&str, Type); 0]));
    let analysis = analyze_expression(&parsed, sql, &catalog(), &options, Some(&Type::Date))
        .expect("assignment supplies the undeclared parameter type");
    assert_eq!(analysis.expression().ty(), &Type::Date);
    assert_eq!(
        analysis.undeclared_parameters(),
        Some(&UndeclaredParameters::Named(
            [("value".to_string(), Type::Date)].into_iter().collect()
        ))
    );
    let query = analysis.into_query();
    assert_eq!(
        query.undeclared_parameters(),
        Some(&UndeclaredParameters::Named(
            [("value".to_string(), Type::Date)].into_iter().collect()
        ))
    );
    assert_well_formed(sql, query.statement());
}

#[test]
fn standalone_subquery_columns_remain_distinct_from_the_execution_projection() {
    let sql = "(SELECT SUM(x) FROM t) + @offset";
    let parsed = bigquerysql::parse_expression(sql).expect("parses");
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("offset", Type::Int64)]));
    let analysis = analyze_expression(&parsed, sql, &catalog(), &options, None)
        .expect("query scopes inside an expression allow aggregation");
    assert!(matches!(
        analysis.expression(),
        r::Expr::FunctionCall { .. }
    ));
    assert_well_formed(sql, analysis.into_query().statement());
}

#[test]
fn standalone_type_parameters_and_collation_follow_the_type_tree() {
    use bigquerysql::types::{Collation, TypeParameterTree, TypeParameters};

    let sql = "STRUCT<plain INT64, strings ARRAY<STRING(3) COLLATE 'und:ci'>, amount NUMERIC(5,2)>";
    let parsed = bigquerysql::parse_type(sql).expect("parses");
    let analyzed = bigquerysql::analyze_type(&parsed, sql)
        .expect("standalone type retains both kinds of modifiers");
    assert_eq!(
        analyzed.type_parameters,
        TypeParameterTree {
            parameters: TypeParameters::Unspecified,
            children: vec![
                TypeParameterTree::default(),
                TypeParameterTree {
                    parameters: TypeParameters::Unspecified,
                    children: vec![TypeParameterTree {
                        parameters: TypeParameters::StringLength(3),
                        children: Vec::new(),
                    }],
                },
                TypeParameterTree {
                    parameters: TypeParameters::NumericDigits {
                        precision: 5,
                        scale: 2,
                    },
                    children: Vec::new(),
                },
            ],
        },
    );
    assert_eq!(
        analyzed.collation,
        Collation::Children(
            vec![
                Collation::Unspecified,
                Collation::Children(vec![Collation::UndCi].into()),
                Collation::Unspecified,
            ]
            .into()
        ),
    );
    assert!(analyzed.type_parameters.is_compatible_with(&analyzed.ty));
    assert!(analyzed.collation.is_compatible_with(&analyzed.ty));
}

#[test]
fn a_variable_type_refusal_inside_the_type_is_positioned_at_the_whole_type() {
    for (sql, message) in [
        (
            "STRUCT<x STRING(0)>",
            "STRING length must be greater than 0",
        ),
        (
            "STRUCT<x STRING(MAX)>",
            "Unsupported variable type: STRUCT<x STRING(MAX)>",
        ),
    ] {
        let parsed = bigquerysql::parse_type(sql).expect("parses");
        let error = bigquerysql::service::script::analyze_variable_type(&parsed, sql)
            .expect_err("the variable type is refused");
        assert_eq!(
            error.to_string(),
            format!("{message} at [1:1]"),
            "for `{sql}`"
        );
    }
}

#[test]
fn a_declared_type_that_bigquery_lacks_is_not_found() {
    for (sql, name) in [
        ("DECLARE x UUID; SELECT 1", "UUID"),
        ("DECLARE x ARRAY<UUID>; SELECT 1", "UUID"),
        ("DECLARE x STRUCT<a UUID>; SELECT 1", "UUID"),
        ("DECLARE x INT32; SELECT 1", "INT32"),
        ("DECLARE x FLOAT; SELECT 1", "FLOAT"),
        ("DECLARE x a.b; SELECT 1", "a.b"),
        ("DECLARE x ARRAY<a.b>; SELECT 1", "a.b"),
    ] {
        let script = bigquerysql::parse_script(sql).expect("parses");
        let bigquerysql::ast::StatementKind::VariableDeclaration(declaration) =
            &script.statements[0].kind
        else {
            panic!("a DECLARE statement");
        };
        let ty = declaration.ty.as_ref().expect("a type");
        let error = bigquerysql::service::script::analyze_variable_type(ty, sql)
            .expect_err("the type is not found");
        let message = format!("Type not found: {name} at [1:11]");
        assert_eq!(error.to_string(), message, "{sql}");
    }
}

#[test]
fn a_map_or_function_variable_type_is_unsupported() {
    // Measured 2026-12-09: dry runs of `DECLARE m MAP<STRING, INT64>; SELECT 1` and of the
    // same with `FUNCTION<INT64->INT64>` answer HTTP 500 internalError, so there is no
    // behavior to follow.
    for sql in [
        "MAP<STRING, INT64>",
        "FUNCTION<INT64->INT64>",
        "ARRAY<MAP<STRING, INT64>>",
    ] {
        let parsed = bigquerysql::parse_type(sql).expect("parses");
        let error = bigquerysql::service::script::analyze_variable_type(&parsed, sql)
            .expect_err("the variable type is refused");
        assert_eq!(
            error.kind(),
            bigquerysql::ErrorKind::Unsupported,
            "for `{sql}`"
        );
    }
}

#[test]
fn script_folding_distinguishes_evaluable_calls_from_deferred_expressions() {
    use bigquerysql::service::script::ExpressionEvaluation::{Deferred, Fold};
    for (sql, expected) in [
        ("RAND()", Fold),
        ("GENERATE_UUID()", Fold),
        ("REGEXP_EXTRACT_ALL('abc', '.')", Fold),
        ("REGEXP_EXTRACT_ALL('abc', '[')", Fold),
        ("IF(FALSE, LPAD('x', 2, 'x'), 'xx')", Deferred),
        ("IF(FALSE, (SELECT 'x'), 'xx')", Deferred),
        ("TYPEOF(LPAD('x', 2, 'x'))", Deferred),
        ("ST_AREA(ST_GEOGPOINT(1, 2))", Deferred),
        ("ARRAY<INTERVAL>[]", Fold),
        ("[CAST(NULL AS INTERVAL)]", Fold),
        ("[SAFE_CAST('bad' AS INTERVAL)]", Fold),
        ("[SAFE_CAST(REVERSE('dab') AS INTERVAL)]", Deferred),
        ("[SAFE_CAST((SELECT 'bad') AS INTERVAL)]", Deferred),
        (
            "[IF(TRUE,CAST(NULL AS INTERVAL),CAST(NULL AS INTERVAL))]",
            Deferred,
        ),
        ("[STRUCT(CAST(NULL AS INTERVAL) AS x)]", Fold),
        (
            "[STRUCT(SAFE_CAST(REVERSE('dab') AS INTERVAL) AS x)]",
            Deferred,
        ),
        ("[SAFE_CAST('bad' AS RANGE<DATE>)]", Fold),
        ("[INTERVAL 1 DAY]", Deferred),
        ("[COLLATE('x', 'und:ci')]", Deferred),
    ] {
        let expr = bigquerysql::parse_expression(sql).unwrap();
        let mut evaluation = None;
        bigquerysql::service::script::analyze_expression(
            &expr,
            sql,
            &catalog(),
            &AnalyzeOptions::default(),
            None,
            |expression| {
                evaluation = Some(bigquerysql::service::script::expression_evaluation(
                    expression,
                ));
                false
            },
        )
        .unwrap();
        assert_eq!(evaluation, Some(expected), "for `{sql}`");
    }
}

#[test]
fn successful_script_evaluation_retires_runtime_call_refusals() {
    for sql in ["SAFE.ARRAY_LENGTH([1])", "ARRAY_IS_DISTINCT([1.0, 2.0])"] {
        let expr = bigquerysql::parse_expression(sql).unwrap();
        for folded in [false, true] {
            let result = bigquerysql::service::script::analyze_expression(
                &expr,
                sql,
                &catalog(),
                &AnalyzeOptions::default(),
                None,
                |_| folded,
            );
            assert_eq!(result.is_ok(), folded, "for `{sql}`");
        }
    }
}

#[test]
fn tables_looked_up_before_analysis_are_a_reading_statements_paths() {
    let looked_up = |sql: &str| {
        let stmt = parse(sql).expect("parses");
        let mut paths = bigquerysql::service::prefetch::tables_looked_up_before_analysis(&stmt)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        paths.sort();
        paths
    };
    assert_eq!(
        looked_up(
            "WITH w AS (SELECT 1 AS a) SELECT * FROM w, ds.t AS t, t.arr, \
             (SELECT 1 FROM ds.u), ds.f()"
        ),
        ["ds.t", "ds.u"],
    );
    assert_eq!(
        looked_up("CREATE TABLE ds.c AS SELECT * FROM ds.t"),
        ["ds.t"]
    );
    assert_eq!(
        looked_up("CREATE VIEW ds.v AS SELECT * FROM ds.t"),
        ["ds.t"]
    );
    for sql in [
        "INSERT INTO ds.t SELECT * FROM ds.u",
        "CREATE TEMP TABLE c AS SELECT * FROM ds.t",
        "CREATE TABLE FUNCTION ds.f() AS (SELECT * FROM ds.t)",
        "SELECT 1",
    ] {
        assert!(looked_up(sql).is_empty(), "for `{sql}`");
    }
}

#[test]
fn request_entry_points_reject_a_string_literal_table_before_any_lookup() {
    // BigQuery, 2026-12-05: `SELECT * FROM sq_scratch.sweep FOR SYSTEM_TIME AS OF 1, 'a.csv'`
    // answers at the literal; without it, the snapshot time is refused as no TIMESTAMP.
    let sql = "SELECT * FROM ds.missing FOR SYSTEM_TIME AS OF 1, 'a.csv'";
    let stmt = parse(sql).expect("parses");
    let options = AnalyzeOptions::default();
    let refusal = "String literal table references are not supported at [1:51]";
    let request =
        bigquerysql::service::analyze_request(&stmt, sql, &catalog(), &options).unwrap_err();
    assert_eq!(request.to_string(), refusal);
    let routing =
        bigquerysql::service::read_snapshot_times(&stmt, sql, &catalog(), &options).unwrap_err();
    assert_eq!(routing.to_string(), refusal);
}

#[test]
fn analyzes_each_statement_against_the_whole_input() {
    let catalog = SimpleCatalog::new();
    let sql = "SELECT 1;\nSELECT missing;\nSELECT 3";
    let mut analyses = analyze_statements(sql, &catalog, &AnalyzeOptions::default());

    let first = analyses
        .next()
        .expect("there is a first statement")
        .expect("the first statement parses");
    assert!(first.statement().debug_string().starts_with("QueryStmt"));

    let err = analyses
        .next()
        .expect("there is a second statement")
        .expect_err("the second statement fails analysis");
    assert_eq!(
        err.upstream_string(),
        "ERROR: Unrecognized name: missing [at 2:8]"
    );
    assert!(
        analyses.next().is_none(),
        "an analysis error ends the iterator"
    );
}

#[test]
fn caller_options_are_snapshotted_for_the_whole_walk() {
    let catalog = SimpleCatalog::new();
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("first", Type::Int64),
        ("second", Type::String),
    ]));
    let analyses = analyze_statements("SELECT @first; SELECT @second", &catalog, &options)
        .collect::<Result<Vec<_>, _>>()
        .expect("both declared parameters resolve");

    assert_eq!(analyses.len(), 2);
    assert!(
        analyses[0]
            .statement()
            .debug_string()
            .contains("Parameter(@first) [INT64]")
    );
    assert!(
        analyses[1]
            .statement()
            .debug_string()
            .contains("Parameter(@second) [STRING]")
    );
}

#[test]
fn a_parse_error_is_terminal_too() {
    let catalog = SimpleCatalog::new();
    let mut analyses = analyze_statements(
        "SELECT 1; SELECT ); SELECT 3",
        &catalog,
        &AnalyzeOptions::default(),
    );

    assert!(matches!(analyses.next(), Some(Ok(_))));
    assert!(matches!(analyses.next(), Some(Err(_))));
    assert!(analyses.next().is_none());
}
