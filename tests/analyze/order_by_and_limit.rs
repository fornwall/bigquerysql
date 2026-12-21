use super::{analyzed, assert_cases, catalog, tree, tree_with};
use bigquerysql::ErrorKind;
use bigquerysql::analyze_with;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::resolved::visit::{Node, Visitable as _};
use bigquerysql::{AnalysisKind, AnalyzeOptions, QueryParameters, Type, resolved as r};

#[test]
fn a_limit_count_must_be_a_non_negative_integer_constant() {
    // ASSERT_ROWS_MODIFIED shares LIMIT's operand check but not FEATURE_LIMIT_OFFSET_EXPRESSIONS
    let error = tree(
        &catalog(),
        "INSERT INTO t (x) VALUES (1) ASSERT_ROWS_MODIFIED CAST(1 AS STRING)",
    )
    .unwrap_err();
    assert_eq!(
        error.upstream_string(),
        "ERROR: ASSERT_ROWS_MODIFIED expects an integer literal or parameter [at 1:51]",
    );
    assert_eq!(
        error.kind(),
        ErrorKind::Analysis(AnalysisKind::InvalidClauseArgument)
    );
}

#[test]
fn a_limit_or_offset_operand_may_be_a_query_parameter() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("n", Type::Int64),
        ("s", Type::String),
    ]));
    assert_cases(
        |sql| tree_with(&catalog(), &options, sql),
        "
        SELECT 1 LIMIT @n
        SELECT 1 LIMIT 1 OFFSET @n
        SELECT 1 LIMIT @n OFFSET @n
        SELECT 1 LIMIT @s
          LIMIT expects an integer literal or parameter at [1:16]
        ",
    );
}

#[test]
fn a_scan_is_ordered_only_while_its_order_is_read() {
    for (sql, ordered) in [
        ("SELECT x FROM t ORDER BY x", vec!["OrderBy"]),
        (
            "SELECT x FROM t ORDER BY x LIMIT 1",
            vec!["LimitOffset", "OrderBy"],
        ),
        // The limit still keeps the first rows, though nobody reads its own order.
        (
            "SELECT * FROM (SELECT x FROM t ORDER BY x LIMIT 1)",
            vec!["OrderBy"],
        ),
        (
            "SELECT (SELECT x FROM t ORDER BY x LIMIT 1)",
            vec!["OrderBy"],
        ),
        (
            "(SELECT x FROM t ORDER BY x LIMIT 1) ORDER BY x",
            vec!["OrderBy", "OrderBy"],
        ),
        ("SELECT ARRAY(SELECT x FROM t ORDER BY x)", vec!["OrderBy"]),
        ("SELECT * FROM (SELECT x FROM t ORDER BY x)", vec![]),
        (
            "(SELECT x FROM t ORDER BY x) UNION ALL (SELECT x FROM t ORDER BY x)",
            vec![],
        ),
        (
            "FROM t |> ORDER BY x |> SELECT x",
            vec!["Project", "OrderBy"],
        ),
        ("FROM t |> ORDER BY x |> WHERE x > 1", vec![]),
        ("FROM t |> ORDER BY x |> AGGREGATE COUNT(*)", vec![]),
        (
            "FROM t |> ORDER BY x |> LIMIT 1 |> WHERE x > 1",
            vec!["OrderBy"],
        ),
    ] {
        let statement = analyzed(sql);
        let scans: Vec<_> = statement
            .descendants()
            .filter_map(|node| match node {
                Node::Scan(scan) if scan.is_ordered() => Some(match scan {
                    r::Scan::LimitOffset(_) => "LimitOffset",
                    r::Scan::OrderBy(_) => "OrderBy",
                    r::Scan::Project(_) => "Project",
                    _ => "another scan",
                }),
                _ => None,
            })
            .collect();
        assert_eq!(scans, ordered, "{sql}");
    }
}

#[test]
fn a_composed_query_limit_keeps_parameters_and_columns() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("n", Type::Int64),
        ("skip", Type::Int64),
    ]));
    for sql in [
        "(SELECT x FROM t) ORDER BY -x LIMIT @n OFFSET @skip",
        "(SELECT x FROM t) AS q ORDER BY q.x LIMIT @n OFFSET @skip",
        "SELECT x FROM t UNION ALL SELECT x FROM t ORDER BY -x LIMIT @n OFFSET @skip",
    ] {
        let analysis = analyze_with(sql, &catalog(), &options).expect(sql);
        super::assert_well_formed(sql, analysis.statement());
        let r::Statement::Query(query) = analysis.statement() else {
            panic!("a composed query remains a query statement");
        };
        let r::Scan::LimitOffset(limit) = &query.query else {
            panic!("the outer limit wraps the ordered query");
        };
        assert!(limit.is_ordered, "{sql}");
        assert_eq!(query.output_columns.len(), 1, "{sql}");
        assert_eq!(limit.column_list, [query.output_columns[0].column.clone()]);
        assert!(matches!(
            &limit.limit,
            r::Expr::Parameter { binding: r::ParameterBinding::Name(name), ty, .. }
                if name == "n" && *ty == Type::Int64
        ));
        assert!(matches!(
            &limit.offset,
            Some(r::Expr::Parameter { binding: r::ParameterBinding::Name(name), ty, .. })
                if name == "skip" && *ty == Type::Int64
        ));
    }
}

#[test]
fn a_cast_parameter_sizes_limit_and_tablesample_alike() {
    let declared = |ty: Type| {
        AnalyzeOptions::default().with_query_parameters(QueryParameters::named([("p", ty)]))
    };
    assert_cases(
        |sql| tree_with(&catalog(), &declared(Type::Int64), sql),
        "
        SELECT 1 AS x LIMIT CAST(@p AS INT64)
        SELECT * FROM (SELECT 1 AS x) TABLESAMPLE RESERVOIR (CAST(@p AS INT64) ROWS)
          Unsupported sampling method RESERVOIR for TABLESAMPLE.
        SELECT * FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (1 PERCENT) REPEATABLE(CAST(@p AS INT64))
          REPEATABLE clause is unsupported.
        ",
    );
    assert_cases(
        |sql| tree_with(&catalog(), &declared(Type::String), sql),
        "
        SELECT 1 AS x LIMIT CAST(@p AS INT64)
          LIMIT expects an integer literal or parameter at [1:21]
        SELECT * FROM (SELECT 1 AS x) TABLESAMPLE RESERVOIR (CAST(@p AS INT64) ROWS)
          ROWS expects an integer literal or parameter at [1:54]
        SELECT * FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM (1 PERCENT) REPEATABLE(CAST(@p AS INT64))
          REPEATABLE expects an integer literal or parameter at [1:73]
        ",
    );
}

#[test]
fn a_typed_literal_ordinal_or_window_ordering_is_legal() {
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for sql in [
        "SELECT ARRAY_AGG(x ORDER BY @p) FROM UNNEST([1,2]) AS x",
        "SELECT x FROM UNNEST([1,2]) AS x ORDER BY @p",
    ] {
        assert!(
            tree_with(&catalog(), &string_p, sql)
                .unwrap()
                .contains("Parameter(@p)"),
            "for `{sql}`"
        );
    }
}
