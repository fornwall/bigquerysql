use super::{assert_well_formed, catalog};
use bigquerysql::{
    AnalyzeOptions, Error, ExpressionContext, ParsedIn, QueryParameters, SimpleCatalog, Type,
    UndeclaredParameters, ast, resolved as r,
};
use bigquerysql::{
    analyze, analyze_expression, analyze_parsed, analyze_with, parse, parse_script_statements,
};

#[test]
fn an_unreferenced_table_column_is_pruned_from_the_scan_it_would_have_listed() {
    let catalog = catalog();
    let sql = "SELECT 1 AS c FROM t";
    let stmt = parse(sql).expect("parses");

    let analyzed = analyze_parsed(
        ParsedIn::new(&stmt, sql),
        &catalog,
        &AnalyzeOptions::default(),
    )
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
    TableScan(t) [] column_index_list=[]",
        "pruning is unconditional: upstream GoogleSQL leaves it to \
         `AnalyzerOptions::prune_unused_columns`, whose off default would list `t.x#1, \
         t.label#2` here, and this front end does not take the option",
    );

    assert_eq!(
        analyze_parsed(
            ParsedIn::new(&stmt, sql),
            &catalog,
            &AnalyzeOptions::default(),
        )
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
        ParsedIn::new(&parse(sql).expect("parses"), sql),
        &catalog,
        &AnalyzeOptions::default(),
    )
    .expect("resolves");

    assert_eq!(plain, with);
    assert_eq!(plain, from_stmt);
}

#[test]
fn analyze_statement_refuses_an_empty_path_expression() {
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
    } = &mut select.select_list[0]
    else {
        unreachable!()
    };
    path.names.clear();

    let error = analyze_parsed(
        ParsedIn::new(&stmt, sql),
        &SimpleCatalog::new(),
        &AnalyzeOptions::default(),
    )
    .expect_err("a malformed path must be refused");
    assert_eq!(
        error,
        Error::Unsupported {
            feature: "an empty path expression (the grammar requires at least one name)".to_owned(),
        }
    );
}

#[test]
fn analyze_statement_locates_errors_in_the_text_it_is_given() {
    let sql = "SELECT nope FROM t";
    let stmt = parse(sql).expect("parses");

    assert_eq!(
        analyze_parsed(
            ParsedIn::new(&stmt, sql),
            &catalog(),
            &AnalyzeOptions::default()
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: Unrecognized name: nope [at 1:8]"
    );
    let padded = "\n\n  SELECT nope FROM t";
    let padded_stmt = parse(padded).expect("parses");
    assert_eq!(
        analyze_parsed(
            ParsedIn::new(&padded_stmt, padded),
            &catalog(),
            &AnalyzeOptions::default(),
        )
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
        analyze_expression(
            ParsedIn::new(&expr, sql),
            &catalog(),
            &AnalyzeOptions::default(),
            ExpressionContext::Script,
            None,
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: Unrecognized name: nope [at 2:9]",
        "expression analysis uses the parsed node and its original request spans",
    );
}

#[test]
fn script_evaluator_receives_assignment_coercion_once() {
    let sql = "1 + 2";
    let expr = bigquerysql::parse_expression(sql).unwrap();
    let mut calls = 0;
    let analysis = bigquerysql::service::script::analyze_expression(
        ParsedIn::new(&expr, sql),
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
            ParsedIn::new(&expr, sql),
            &catalog(),
            &AnalyzeOptions::default(),
            target.as_ref(),
            |_| panic!("evaluation must follow successful resolution and coercion"),
        )
        .unwrap_err();
        assert!(!error.is_unsupported());
    }
}

#[test]
fn analyze_expression_resolves_one_anonymous_output_column() {
    let sql = "DECLARE v INT64;\nSET v = 1 + 2";
    let expr = assignment_value(sql);

    let stmt = analyze_expression(
        ParsedIn::new(&expr, sql),
        &catalog(),
        &AnalyzeOptions::default(),
        ExpressionContext::Script,
        None,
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
    SingleRowScan",
        "one column, unaliased and over no table — the shape a caller evaluating a script \
         value reads its single cell out of",
    );
}

#[test]
fn assignment_analysis_narrows_a_nonliteral_int64_to_int32() {
    let sql = "DECLARE v INT64;\nSET v = TestConstantInt64 + 1";
    let expr = assignment_value(sql);

    let stmt = analyze_expression(
        ParsedIn::new(&expr, sql),
        &catalog(),
        &AnalyzeOptions::default(),
        ExpressionContext::Script,
        Some(&Type::Int32),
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
    let analysis = analyze_expression(
        ParsedIn::new(&parsed, sql),
        &catalog(),
        &options,
        ExpressionContext::Standalone,
        Some(&Type::Date),
    )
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
    let analysis = analyze_expression(
        ParsedIn::new(&parsed, sql),
        &catalog(),
        &options,
        ExpressionContext::Standalone,
        None,
    )
    .expect("query scopes inside an expression allow aggregation");
    assert!(matches!(
        analysis.expression(),
        r::Expr::FunctionCall { .. }
    ));
    assert_well_formed(sql, analysis.into_query().statement());
}

#[test]
fn standalone_type_parameters_and_collation_follow_the_type_tree() {
    use bigquerysql::types::{Collation, ParameterBound, TypeParameterTree, TypeParameters};

    let sql = "STRUCT<plain INT64, strings ARRAY<STRING(3) COLLATE 'und:ci'>, amount NUMERIC(5,2)>";
    let parsed = bigquerysql::parse_type(sql).expect("parses");
    let analyzed = bigquerysql::analyze_type(ParsedIn::new(&parsed, sql), &catalog())
        .expect("standalone type retains both kinds of modifiers");
    assert_eq!(
        analyzed.type_parameters,
        TypeParameterTree {
            parameters: TypeParameters::Unwritten,
            children: vec![
                TypeParameterTree::default(),
                TypeParameterTree {
                    parameters: TypeParameters::Unwritten,
                    children: vec![TypeParameterTree {
                        parameters: TypeParameters::StringLength(ParameterBound::Written(3)),
                        children: Vec::new(),
                    }],
                },
                TypeParameterTree {
                    parameters: TypeParameters::NumericDigits {
                        precision: ParameterBound::Written(5),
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
fn a_variable_type_refusal_found_inside_the_type_is_positioned_at_the_whole_type() {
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
        let error = bigquerysql::service::script::analyze_variable_type(
            ParsedIn::new(&parsed, sql),
            &catalog(),
        )
        .expect_err("the variable type is refused");
        assert_eq!(
            error.bigquery_string(),
            format!("{message} at [1:1]"),
            "smallquery-spectests' parameterized-variables.yml pins `DECLARE s {sql}` answering \
             at [1:11], the first column of the written type, not of the field type inside it"
        );
    }
}

#[test]
fn script_folding_distinguishes_evaluable_calls_from_deferred_expressions() {
    for (sql, expected) in [
        ("RAND()", true),
        ("GENERATE_UUID()", true),
        ("REGEXP_EXTRACT_ALL('abc', '.')", true),
        ("REGEXP_EXTRACT_ALL('abc', '[')", true),
        ("IF(FALSE, LPAD('x', 2, 'x'), 'xx')", false),
        ("IF(FALSE, (SELECT 'x'), 'xx')", false),
        ("TYPEOF(LPAD('x', 2, 'x'))", false),
        ("ARRAY<INTERVAL>[]", true),
        ("[CAST(NULL AS INTERVAL)]", true),
        ("[SAFE_CAST('bad' AS INTERVAL)]", true),
        ("[SAFE_CAST(REVERSE('dab') AS INTERVAL)]", false),
        (
            "[IF(TRUE,CAST(NULL AS INTERVAL),CAST(NULL AS INTERVAL))]",
            false,
        ),
        ("[STRUCT(CAST(NULL AS INTERVAL) AS x)]", true),
        (
            "[STRUCT(SAFE_CAST(REVERSE('dab') AS INTERVAL) AS x)]",
            false,
        ),
        ("[SAFE_CAST('bad' AS RANGE<DATE>)]", true),
        ("[INTERVAL 1 DAY]", false),
        ("[COLLATE('x', 'und:ci')]", false),
    ] {
        let expr = bigquerysql::parse_expression(sql).unwrap();
        let mut eligibility = None;
        bigquerysql::service::script::analyze_expression(
            ParsedIn::new(&expr, sql),
            &catalog(),
            &AnalyzeOptions::default(),
            None,
            |expression| {
                eligibility = Some(matches!(
                    bigquerysql::service::script::expression_evaluation(expression),
                    bigquerysql::service::script::ExpressionEvaluation::Fold
                ));
                false
            },
        )
        .unwrap();
        assert_eq!(eligibility, Some(expected), "{sql}");
    }
}

#[test]
fn script_folding_defers_measured_calls_without_needing_runtime_support() {
    let sql = "ST_AREA(ST_GEOGPOINT(1, 2))";
    let expr = bigquerysql::parse_expression(sql).unwrap();
    let mut eligibility = None;
    bigquerysql::service::script::analyze_expression(
        ParsedIn::new(&expr, sql),
        &catalog(),
        &AnalyzeOptions::default(),
        None,
        |expression| {
            eligibility = Some(bigquerysql::service::script::expression_evaluation(
                expression,
            ));
            false
        },
    )
    .unwrap();
    assert_eq!(
        eligibility,
        Some(bigquerysql::service::script::ExpressionEvaluation::Deferred)
    );
}

#[test]
fn successful_script_evaluation_retires_runtime_call_refusals() {
    for sql in ["SAFE.ARRAY_LENGTH([1])", "ARRAY_IS_DISTINCT([1.0, 2.0])"] {
        let expr = bigquerysql::parse_expression(sql).unwrap();
        for folded in [false, true] {
            let result = bigquerysql::service::script::analyze_expression(
                ParsedIn::new(&expr, sql),
                &catalog(),
                &AnalyzeOptions::default(),
                None,
                |_| folded,
            );
            assert_eq!(result.is_ok(), folded, "{sql}");
        }
    }
}

#[test]
fn deferred_array_expressions_do_not_request_constant_evaluation() {
    let sql = "[SAFE_CAST((SELECT 'bad') AS INTERVAL)]";
    let expr = bigquerysql::parse_expression(sql).unwrap();
    bigquerysql::service::script::analyze_expression(
        ParsedIn::new(&expr, sql),
        &catalog(),
        &AnalyzeOptions::default(),
        None,
        |expression| {
            assert_eq!(
                bigquerysql::service::script::expression_evaluation(expression),
                bigquerysql::service::script::ExpressionEvaluation::Deferred
            );
            false
        },
    )
    .unwrap();
}

#[test]
fn the_tables_looked_up_before_analysis_are_a_reading_statements_catalog_paths() {
    let looked_up = |sql: &str| {
        let stmt = parse(sql).expect("parses");
        let mut paths = bigquerysql::service::tables_looked_up_before_analysis(&stmt)
            .iter()
            .map(|path| path.to_sql())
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
        assert!(looked_up(sql).is_empty(), "{sql}");
    }
}
