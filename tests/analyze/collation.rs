use super::{ACCEPTED, assert_outcomes_against, catalog, udf_stub::StubFunction};
use bigquerysql::analyze;
use bigquerysql::{
    Analysis, Column, SimpleCatalog, SimpleTable, Span, Type,
    catalog::{UserDefinedArgument, UserDefinedArgumentType, UserDefinedFunctionSignature},
    resolved as r,
    resolved::ArgumentCardinality,
    resolved::visit::{Node, Visitable},
    types::Collation,
};

#[test]
fn a_user_defined_function_accepts_a_collated_argument() {
    let catalog = SimpleCatalog::new().with_function(StubFunction::new(
        ["jsf"],
        vec![UserDefinedFunctionSignature {
            arguments: vec![UserDefinedArgument {
                name: Some("x".to_string()),
                ty: UserDefinedArgumentType::Concrete(Type::String),
                cardinality: ArgumentCardinality::Required,
                is_not_aggregate: false,
            }],
            result_type: Type::String,
        }],
    ));
    // Upstream sets `rejects_collation` on every non-SQL function signature; BigQuery does not.
    assert_outcomes_against(
        &catalog,
        &[("SELECT jsf(COLLATE('a', 'und:ci'))", ACCEPTED)],
    );
}

#[test]
fn only_a_written_collation_spec_is_refused() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "collated",
        vec![Column::new("b", Type::String).with_collation(Collation::named("binary"))],
    ));
    // Upstream accepts the catalog's collation; BigQuery has no `binary` column to ask about.
    assert_outcomes_against(
        &catalog,
        &[
            ("CREATE TABLE t2 AS SELECT b FROM collated", ACCEPTED),
            ("CREATE VIEW v2 AS SELECT b FROM collated", ACCEPTED),
            (
                "CREATE TABLE t2 AS SELECT CONCAT(b, 'x') AS c FROM collated",
                ACCEPTED,
            ),
            ("SELECT b FROM collated", ACCEPTED),
            (
                "CREATE TABLE t2 AS SELECT COLLATE(b, 'binary') AS c FROM collated",
                "Collation 'binary' is unsupported.",
            ),
        ],
    );
}

fn array_scan_columns(sql: &str) -> (Collation, Option<Collation>) {
    let stmt = analyze(sql, &catalog()).expect("resolves").into_statement();
    let scans: Vec<&r::ArrayScan> = stmt
        .descendants()
        .filter_map(|node| match node {
            Node::Scan(r::Scan::Array(scan)) => Some(&**scan),
            _ => None,
        })
        .collect();
    let [scan] = scans[..] else {
        panic!("{sql} should resolve to exactly one ArrayScan");
    };
    let [element] = &scan.element_column_list[..] else {
        panic!("{sql} should produce exactly one element column");
    };
    (
        element.collation.clone(),
        scan.array_offset_column
            .as_ref()
            .map(|column| column.collation.clone()),
    )
}

#[test]
fn an_array_scan_element_keeps_the_element_collation() {
    for (sql, expected) in [
        (
            "SELECT x FROM UNNEST([COLLATE('a','und:ci')]) AS x",
            Collation::UndCi,
        ),
        ("SELECT x FROM UNNEST(['a']) AS x", Collation::Unspecified),
        (
            "WITH s AS (SELECT [COLLATE('a','und:ci')] AS a) SELECT x FROM s, s.a AS x",
            Collation::UndCi,
        ),
        (
            "WITH s AS (SELECT STRUCT([COLLATE('a','und:ci')] AS a) AS f) \
             SELECT x FROM s, s.f.a AS x",
            Collation::UndCi,
        ),
    ] {
        assert_eq!(array_scan_columns(sql).0, expected, "for `{sql}`");
    }
}

#[test]
fn an_array_scan_offset_column_is_uncollated() {
    assert_eq!(
        array_scan_columns("SELECT x, o FROM UNNEST([COLLATE('a','und:ci')]) AS x WITH OFFSET o"),
        (Collation::UndCi, Some(Collation::Unspecified)),
    );
}

#[test]
fn precomputed_grouping_columns_keep_the_expression_collation() {
    for sql in [
        "SELECT s.b AS foo, COUNT(*) AS n FROM \
         (SELECT STRUCT(COLLATE(x, 'und:ci') AS b) AS s \
         FROM UNNEST(['a', 'A', 'b']) AS x) GROUP BY s.b HAVING foo = 'A'",
        "SELECT COLLATE(x, 'und:ci') AS foo, COUNT(*) AS n \
         FROM UNNEST(['a', 'A', 'b']) AS x GROUP BY foo HAVING foo = 'A'",
        "SELECT STRUCT(COLLATE(x, 'und:ci') AS b) AS foo, COUNT(*) AS n \
         FROM UNNEST(['a', 'A', 'b']) AS x GROUP BY ALL HAVING foo.b = 'A'",
    ] {
        let statement = analyze(sql, &catalog()).expect(sql).into_statement();
        let mut found = false;
        for node in statement.descendants() {
            let Node::Scan(r::Scan::Project(project)) = node else {
                continue;
            };
            for computed in &project.exprs {
                if computed.column.table_name.as_ref() != "$pre_groupby" {
                    continue;
                }
                found = true;
                assert!(
                    computed.expr.value_collation().is_specified(),
                    "for `{sql}`"
                );
                assert_eq!(
                    computed.column.collation,
                    computed.expr.value_collation(),
                    "for `{sql}`",
                );
            }
        }
        assert!(found, "no $pre_groupby column for `{sql}`");
    }
}

#[test]
fn a_match_recognize_partition_key_and_measure_keep_their_collation() {
    // BigQuery returns eq = true for both: the comparison is case-insensitive.
    for sql in [
        "SELECT m = 'a' AS eq FROM (SELECT COLLATE('A','und:ci') AS u, 1 AS x) \
         MATCH_RECOGNIZE(ORDER BY x MEASURES MIN(u) AS m PATTERN (a) DEFINE a AS TRUE)",
        "SELECT p = 'a' AS eq FROM (SELECT COLLATE('A','und:ci') AS p, 1 AS x) \
         MATCH_RECOGNIZE(PARTITION BY p ORDER BY x MEASURES MIN(x) AS m PATTERN (a) \
         DEFINE a AS TRUE)",
    ] {
        let statement = analyze(sql, &catalog()).expect(sql).into_statement();
        let operation = statement
            .descendants()
            .find_map(|node| match node {
                Node::Expr(r::Expr::FunctionCall {
                    function,
                    collation_list,
                    ..
                }) if function.name() == "$equal" => Some(collation_list.operation().cloned()),
                _ => None,
            })
            .expect("the outer comparison resolves to $equal");
        assert_eq!(operation, Some(Collation::UndCi), "for `{sql}`");
    }
}

fn collated_catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("u", Type::String).with_collation(Collation::UndCi),
                Column::new("b", Type::String).with_collation(Collation::named("binary")),
            ],
        ))
        .with_table(SimpleTable::new(
            "tb",
            vec![Column::new("u", Type::String).with_collation(Collation::named("binary"))],
        ))
}

fn analyze_collated(sql: &str) -> Analysis {
    analyze(sql, &collated_catalog()).expect(sql)
}

fn first<'a, T>(analysis: &'a Analysis, pick: impl FnMut(Node<'a>) -> Option<T>) -> T {
    analysis
        .statement()
        .descendants()
        .find_map(pick)
        .expect("the query under test contains the node")
}

fn first_output_collation(analysis: &Analysis) -> &Collation {
    let r::Statement::Query(query) = analysis.statement() else {
        panic!("expected a query");
    };
    &query.output_columns[0].column.collation
}

fn call_named<'a>(analysis: &'a Analysis, name: &str) -> &'a r::Expr {
    first(analysis, |node| {
        node.as_expr().filter(|expr| {
            matches!(expr, r::Expr::FunctionCall { function, .. } if function.name() == name)
        })
    })
}

fn collations<'a>(list: impl Iterator<Item = &'a Collation>) -> Vec<Collation> {
    list.cloned().collect()
}

fn only_aggregate_scan(analysis: &Analysis) -> &r::AggregateScan {
    let mut scans = analysis
        .statement()
        .descendants()
        .filter_map(|node| match node {
            Node::Scan(r::Scan::Aggregate(scan)) => Some(scan),
            _ => None,
        });
    let scan = scans.next().expect("an AggregateScan");
    assert!(scans.next().is_none(), "exactly one aggregate scan");
    scan
}

#[test]
fn collate_attaches_and_removes_a_typed_value_annotation() {
    for (sql, expected) in [
        ("SELECT COLLATE('a', 'und:ci') AS s", Collation::UndCi),
        (
            "SELECT COLLATE(COLLATE('a', 'und:ci'), '') AS s",
            Collation::Unspecified,
        ),
    ] {
        let analysis = analyze_collated(sql);
        assert_eq!(*first_output_collation(&analysis), expected, "{sql}");
        assert_eq!(
            call_named(&analysis, "collate").value_collation(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn a_non_literal_collate_spec_is_refused_at_the_call() {
    let error = analyze("SELECT COLLATE('a', 1)", &SimpleCatalog::new()).unwrap_err();
    assert_eq!(error.span(), Some(Span::new(7, 22)), "{error:?}");
    assert_eq!(
        error.message(),
        "The second argument of COLLATE() must be a string literal"
    );
}

#[test]
fn expression_collations_propagate_through_calls_arrays_and_case() {
    #[rustfmt::skip]
    let cases = [
        ("SELECT CONCAT(u, 'x') AS x FROM t", Collation::UndCi),
        ("SELECT [u] AS x FROM t", Collation::Children(vec![Collation::UndCi].into())),
        ("SELECT [u][OFFSET(0)] AS x FROM t", Collation::UndCi),
        ("SELECT CASE WHEN true THEN u ELSE 'x' END AS x FROM t", Collation::UndCi),
        ("SELECT CASE u WHEN 'X' THEN u ELSE 'x' END AS x FROM t", Collation::UndCi),
        ("SELECT MIN(u) AS x FROM t", Collation::UndCi),
        ("SELECT ARRAY_AGG(u) AS x FROM t", Collation::Children(vec![Collation::UndCi].into())),
        ("SELECT MIN(u) OVER () AS x FROM t", Collation::UndCi),
    ];
    for (sql, expected) in cases {
        assert_eq!(
            *first_output_collation(&analyze_collated(sql)),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn comparisons_and_value_case_carry_operation_collation() {
    for (sql, function) in [
        ("SELECT u = 'X' FROM t", "$equal"),
        (
            "SELECT CASE u WHEN 'X' THEN 1 ELSE 2 END FROM t",
            "$case_with_value",
        ),
    ] {
        let analysis = analyze_collated(sql);
        let r::Expr::FunctionCall { collation_list, .. } = call_named(&analysis, function) else {
            unreachable!("call_named finds a call")
        };
        assert_eq!(collation_list.operation(), Some(&Collation::UndCi), "{sql}");
    }
}

#[test]
fn a_column_built_from_the_empty_bigquery_spec_conflicts_with_nothing() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "coll_t",
        vec![
            Column::new("b", Type::String).with_collation(Collation::named("")),
            Column::new("u", Type::String).with_collation(Collation::named("und:ci")),
        ],
    ));
    // dry runs of 2026-07-31 against `sq_scratch.coll_t (b STRING COLLATE '', u STRING
    // COLLATE 'und:ci')`; `binary`, unlike the empty spec, conflicts with und:ci
    assert_outcomes_against(
        &catalog,
        &[
            ("SELECT CONCAT(b, u) FROM coll_t", ACCEPTED),
            ("SELECT CONCAT(u, b) FROM coll_t", ACCEPTED),
            ("SELECT b = u FROM coll_t", ACCEPTED),
            (
                "SELECT 1 FROM coll_t JOIN (SELECT COLLATE('x', 'und:ci') AS b) s USING (b)",
                ACCEPTED,
            ),
        ],
    );
}

#[test]
fn relational_keys_and_subqueries_carry_value_collations() {
    let grouped = analyze_collated("SELECT u, COUNT(*) FROM t GROUP BY u");
    let aggregate = only_aggregate_scan(&grouped);
    assert_eq!(
        collations(aggregate.base.key_collations()),
        [Collation::UndCi]
    );
    assert_eq!(
        aggregate.base.group_by_list[0].column.collation,
        Collation::UndCi
    );

    let ordered = analyze_collated("SELECT u FROM t ORDER BY u");
    let order_by = first(&ordered, |node| match node {
        Node::Scan(r::Scan::OrderBy(scan)) => Some(scan),
        _ => None,
    });
    assert_eq!(order_by.items[0].collation, Collation::UndCi);

    let windowed = analyze_collated("SELECT ROW_NUMBER() OVER (PARTITION BY u ORDER BY u) FROM t");
    let group = first(&windowed, |node| match node {
        Node::AnalyticFunctionGroup(group) => Some(group),
        _ => None,
    });
    assert_eq!(
        collations(group.partition_by.as_ref().unwrap().key_collations()),
        [Collation::UndCi]
    );
    assert_eq!(
        group.order_by.as_ref().unwrap().order_by_item_list[0].collation,
        Collation::UndCi
    );

    let in_query = analyze_collated("SELECT u IN (SELECT 'x') FROM t");
    let subquery = first(&in_query, |node| match node {
        Node::Expr(r::Expr::SubqueryExpr(expr)) => Some(expr),
        _ => None,
    });
    assert_eq!(subquery.in_collation, Collation::UndCi);
}

#[test]
fn select_distinct_carries_collation_onto_the_columns_it_mints() {
    let one = analyze_collated("SELECT DISTINCT u FROM t");
    let scan = only_aggregate_scan(&one);
    assert_eq!(
        scan.base.group_by_list[0].column.collation,
        Collation::UndCi
    );
    assert_eq!(collations(scan.base.key_collations()), [Collation::UndCi]);

    let mixed = analyze_collated("SELECT DISTINCT 'x', u FROM t");
    assert_eq!(
        collations(only_aggregate_scan(&mixed).base.key_collations()),
        [Collation::Unspecified, Collation::UndCi],
        "an uncollated key is a placeholder once any key carries a collation"
    );

    let uncollated = analyze_collated("SELECT DISTINCT 1, 'abc' FROM t");
    assert!(collations(only_aggregate_scan(&uncollated).base.key_collations()).is_empty());

    let ordered = analyze_collated("SELECT DISTINCT u FROM t ORDER BY u");
    let order_by = first(&ordered, |node| match node {
        Node::Scan(r::Scan::OrderBy(scan)) => Some(scan),
        _ => None,
    });
    assert_eq!(order_by.items[0].collation, Collation::UndCi);
}

#[test]
fn set_operations_and_full_using_joins_propagate_collation() {
    let set = analyze_collated("SELECT u AS x FROM t UNION ALL SELECT 'x'");
    let set_scan = first(&set, |node| match node {
        Node::Scan(r::Scan::SetOperation(scan)) => Some(scan),
        _ => None,
    });
    assert_eq!(set_scan.column_list[0].collation, Collation::UndCi);

    let joined = analyze_collated("SELECT u FROM t AS a FULL JOIN t AS z USING (u)");
    assert_eq!(*first_output_collation(&joined), Collation::UndCi);
}

// The resolved-tree goldens for these statements render types without collation.
#[test]
fn coercion_casts_and_by_name_reordering_keep_column_collation() {
    let und_ci_second_field =
        Collation::Children(vec![Collation::Unspecified, Collation::UndCi].into());
    for (sql, expected) in [
        (
            "CREATE TABLE t (s STRING COLLATE 'und:ci', n NUMERIC) AS SELECT 'a', 1",
            vec![Collation::UndCi, Collation::Unspecified],
        ),
        (
            "CREATE TABLE t (s STRING, n NUMERIC) AS SELECT COLLATE('a','und:ci'), 1",
            vec![Collation::Unspecified, Collation::Unspecified],
        ),
        (
            "CREATE TABLE t (s STRUCT<n FLOAT64, x STRING COLLATE 'und:ci'>) AS \
             SELECT STRUCT(1, 'a')",
            vec![und_ci_second_field],
        ),
    ] {
        let r::Statement::CreateTableAsSelect(ctas) = super::analyzed(sql) else {
            panic!("`{sql}` is a CREATE TABLE AS SELECT");
        };
        let output = collations(ctas.output_column_list.iter().map(|c| &c.column.collation));
        assert_eq!(output, expected, "{sql}");
    }

    for (sql, expected) in [
        (
            "INSERT INTO collated_insert (v,s) SELECT 1, 'abc'",
            vec![Collation::Unspecified, Collation::UndCi],
        ),
        (
            "INSERT INTO collated_insert (s,arr) SELECT 'abc', []",
            vec![
                Collation::UndCi,
                Collation::Children(vec![Collation::UndCi].into()),
            ],
        ),
    ] {
        let r::Statement::Insert(insert) = super::analyzed(sql) else {
            panic!("`{sql}` is an INSERT");
        };
        let r::InsertSource::Query {
            output_column_list, ..
        } = &insert.source
        else {
            panic!("`{sql}` inserts a query");
        };
        let output = collations(output_column_list.iter().map(|column| &column.collation));
        assert_eq!(output, expected, "{sql}");
    }

    let r::Statement::Query(recursive) = super::analyzed(
        "WITH RECURSIVE t AS (SELECT 1 AS a, COLLATE('x', 'und:ci') AS b UNION ALL BY NAME \
         SELECT b, a + 1 AS a FROM t WHERE a < 2) SELECT * FROM t",
    ) else {
        panic!("a query");
    };
    let output = collations(recursive.output_columns.iter().map(|c| &c.column.collation));
    assert_eq!(output, [Collation::Unspecified, Collation::UndCi]);

    let struct_cast = analyze_collated(
        "WITH t AS (SELECT STRUCT(1 AS n, COLLATE('a', 'und:ci') AS s) AS x) \
         SELECT IF(TRUE, x, STRUCT(2.0 AS n, 'b' AS s)).s = 'A' FROM t",
    );
    let r::Expr::FunctionCall { collation_list, .. } = call_named(&struct_cast, "$equal") else {
        unreachable!("call_named returns a call");
    };
    assert_eq!(collation_list.operation(), Some(&Collation::UndCi));
}

#[test]
fn a_catalog_collation_conflict_is_an_exact_analysis_error() {
    for (sql, span, message) in [
        (
            "SELECT CONCAT(u, b) FROM t",
            Span::new(7, 19),
            "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 \
             (\"binary\") in function CONCAT is not compatible with other arguments",
        ),
        (
            "SELECT u AS x FROM t UNION ALL SELECT b FROM t",
            Span::new(0, 46),
            "Collation conflict: \"binary\" vs. \"und:ci\"; in column 1, item 2 of set operation scan",
        ),
        (
            "SELECT b IN (SELECT u FROM t) FROM t",
            Span::new(13, 28),
            "Collation conflict: \"binary\" vs. \"und:ci\". Collation for IN operator is \
             different on input expr (\"binary\") and subquery column (\"und:ci\")",
        ),
    ] {
        let error = analyze(sql, &collated_catalog()).unwrap_err();
        assert_eq!(error.span(), Some(span), "{sql}: {error:?}");
        assert_eq!(error.message(), message, "{sql}");
    }
}

#[test]
fn a_recursive_scan_has_its_own_collation_conflict_sites() {
    // also answered for the same subquery inside an outer WITH RECURSIVE (dry runs 2026-07-31)
    let nested = "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL \
                  SELECT 'b' FROM r WHERE false) SELECT x FROM r LIMIT 1)";
    assert_eq!(
        analyze(nested, &SimpleCatalog::new())
            .unwrap_err()
            .message(),
        "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS \
         SELECT, CREATE VIEW, INSERT, EXPORT DATA statements."
    );
}

#[test]
fn a_using_collation_conflict_is_worded_as_an_equality_failure() {
    // dry runs against bigquerytest-503519, 2026-07-31, answered this sentence with `binary`
    // keys from COLLATE subqueries, UNNEST arrays and UNNEST structs alike
    let error = analyze("SELECT 1 FROM t JOIN tb USING(u)", &collated_catalog()).unwrap_err();
    assert_eq!(error.span(), Some(Span::new(30, 31)), "{error:?}");
    assert_eq!(
        error.message(),
        "Column 'u' in USING has types that do not support equality comparison: STRING"
    );
}

#[test]
fn a_null_order_resolves_and_collate_beside_it_is_refused() {
    let catalog =
        SimpleCatalog::new().with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
    #[rustfmt::skip]
    let replies = [
        ("SELECT x FROM t ORDER BY x NULLS FIRST", ACCEPTED),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x NULLS LAST) FROM t", ACCEPTED),
        ("SELECT x FROM t ORDER BY x COLLATE 'und:ci' NULLS LAST", "COLLATE is not supported at [1:28]"),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci' NULLS LAST) FROM t", "COLLATE is not supported at [1:38]"),
        ("SELECT x FROM t ORDER BY x COLLATE 'und:ci', missing", "Unrecognized name: missing at [1:46]"),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci', missing) FROM t", "Unrecognized name: missing at [1:56]"),
    ];
    assert_outcomes_against(&catalog, &replies);
}
