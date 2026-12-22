use super::{assert_well_formed, catalog};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{
    AnalyzeOptions, Error, QueryParameters, SimpleCatalog, Type, UndeclaredParameters, ast,
    resolved as r,
};
use bigquerysql::{
    analyze, analyze_expression, analyze_parsed, analyze_statements, analyze_with, parse,
};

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
    let sql = "\n\n  SELECT nope FROM t";
    let stmt = parse(sql).expect("parses");

    assert_eq!(
        analyze_parsed(&stmt, sql, &catalog(), &AnalyzeOptions::default())
            .unwrap_err()
            .upstream_string(),
        "ERROR: Unrecognized name: nope [at 3:10]"
    );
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
fn statements_are_analyzed_with_the_same_options_up_to_the_first_error() {
    let catalog = SimpleCatalog::new();
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("first", Type::Int64),
        ("second", Type::String),
    ]));
    for (sql, refusal) in [
        (
            "SELECT @first;\nSELECT @second; SELECT missing; SELECT 3",
            "Unrecognized name: missing at [2:24]",
        ),
        (
            "SELECT @first;\nSELECT @second; SELECT ); SELECT 3",
            "Syntax error: Unexpected \")\" at [2:24]",
        ),
    ] {
        let mut analyses = analyze_statements(sql, &catalog, &options);
        let mut next = || {
            analyses
                .next()
                .expect("another statement")
                .map(|a| a.statement().debug_string())
        };
        assert!(next().unwrap().contains("Parameter(@first) [INT64]"));
        assert!(next().unwrap().contains("Parameter(@second) [STRING]"));
        assert_eq!(next().unwrap_err().to_string(), refusal);
        assert!(analyses.next().is_none());
    }
}
