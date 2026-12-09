use super::{
    ACCEPTED, assert_outcomes, assert_outcomes_against, assert_product_restrictions,
    assert_resolves, catalog, udf_stub::StubFunction,
};
use bigquerysql::analyze;
use bigquerysql::{
    Analysis, Column, SimpleCatalog, SimpleTable, Span, Type,
    catalog::{UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature},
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
            arguments: vec![UserDefinedArgumentInfo {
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
    assert_outcomes(&[(
        "SELECT REGEXP_CONTAINS(COLLATE('a', 'und:ci'), 'a')",
        "Collation is not allowed on argument 1 (\"und:ci\"). Use COLLATE(arg, '') to remove \
         collation at [1:8]",
    )]);
}

#[test]
fn an_order_by_collate_suffix_is_not_supported() {
    assert_outcomes(&[(
        "SELECT x, ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci') FROM UNNEST(['a']) AS x",
        "COLLATE is not supported at [1:41]",
    )]);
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

#[test]
fn a_temp_table_outside_a_script_is_refused_before_its_collation() {
    let refusal = "Use of CREATE TEMPORARY TABLE requires a script or session";
    assert_outcomes(&[
        (
            "CREATE TEMP TABLE zz_tmp (x STRING COLLATE 'binary')",
            refusal,
        ),
        (
            "CREATE TEMP TABLE zz_tmp AS SELECT COLLATE('a','binary') AS x",
            refusal,
        ),
    ]);
}

#[test]
fn bigquery_collation_specs_are_the_empty_one_and_und_ci() {
    assert_resolves(&[
        "SELECT COLLATE('a', '')",
        "SELECT COLLATE('a', 'und:ci')",
        "CREATE TABLE tt (x STRING COLLATE '')",
        "CREATE TABLE tt (x STRING COLLATE 'und:ci')",
        "CREATE TABLE tt (x STRING) DEFAULT COLLATE ''",
        "CREATE SCHEMA ds DEFAULT COLLATE ''",
        "CREATE SCHEMA ds DEFAULT COLLATE 'und:ci'",
    ]);
    // The refusal is worded differently in COLLATE() and in a DDL spec.
    assert_product_restrictions(&[
        (
            "SELECT COLLATE('a', 'binary')",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE SCHEMA ds DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "SELECT COLLATE('a', 'en:ci')",
            "Collation 'en:ci' in collate function is not supported.",
        ),
        (
            "SELECT COLLATE('a', 'zzz_not_a_collation')",
            "Collation 'zzz_not_a_collation' in collate function is not supported.",
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE 'en:ci')",
            "Collation 'en:ci' is unsupported.",
        ),
    ]);
    // BigQuery answers the referenced table's missing primary key first, which needs a catalog.
    assert_resolves(&[
        "CREATE TABLE tt (x STRING COLLATE 'binary', \
         FOREIGN KEY (x) REFERENCES gt_person(name) NOT ENFORCED)",
        "CREATE TABLE tt (x STRING, \
         FOREIGN KEY (x) REFERENCES gt_person(name) NOT ENFORCED) \
         AS SELECT COLLATE('a','binary') AS x",
    ]);
}

#[test]
fn an_empty_column_collation_overrides_the_table_default() {
    let refusal = "Fields specified for clustering cannot have collation. Invalid field: x.";
    assert_outcomes(&[
        (
            "CREATE TABLE tt (x STRING COLLATE 'und:ci') CLUSTER BY x",
            refusal,
        ),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            refusal,
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE '') DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            ACCEPTED,
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE '') CLUSTER BY x",
            ACCEPTED,
        ),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE '' CLUSTER BY x",
            ACCEPTED,
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE 'und:ci') DEFAULT COLLATE '' CLUSTER BY x",
            refusal,
        ),
    ]);
}

#[test]
fn collation_conflicts_name_the_argument_by_name_or_position() {
    assert_outcomes(&[
        (
            "SELECT ARRAY_INCLUDES([COLLATE('a','en:ci')], COLLATE('b','fr:ci'))",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument search_value \
             (\"fr:ci\") in function ARRAY_INCLUDES is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES([COLLATE('a','und:ci')], COLLATE('b','fr:ci'))",
            "Collation conflict: \"fr:ci\" vs. \"und:ci\". Collation on argument search_value \
             (\"fr:ci\") in function ARRAY_INCLUDES is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES([COLLATE('a','fr:ci')], COLLATE('b','und:ci'))",
            "Collation conflict: \"und:ci\" vs. \"fr:ci\". Collation on argument search_value \
             (\"und:ci\") in function ARRAY_INCLUDES is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES_ANY([COLLATE('a','en:ci')], [COLLATE('b','fr:ci')])",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument search_values \
             (\"fr:ci\") in function ARRAY_INCLUDES_ANY is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES_ANY([COLLATE('a','und:ci')], [COLLATE('b','fr:ci')])",
            "Collation conflict: \"fr:ci\" vs. \"und:ci\". Collation on argument search_values \
             (\"fr:ci\") in function ARRAY_INCLUDES_ANY is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES_ALL([COLLATE('a','en:ci')], [COLLATE('b','fr:ci')])",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument search_values \
             (\"fr:ci\") in function ARRAY_INCLUDES_ALL is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES_ALL([COLLATE('a','und:ci')], [COLLATE('b','fr:ci')])",
            "Collation conflict: \"fr:ci\" vs. \"und:ci\". Collation on argument search_values \
             (\"fr:ci\") in function ARRAY_INCLUDES_ALL is not compatible with other arguments \
             at [1:8]",
        ),
        (
            "SELECT ARRAY_TO_STRING([COLLATE('a','und:ci')], COLLATE(',','fr:ci'))",
            "Collation conflict: \"fr:ci\" vs. \"und:ci\". Collation on argument 2 (\"fr:ci\") \
             in function ARRAY_TO_STRING is not compatible with other arguments at [1:8]",
        ),
        (
            "SELECT RANGE_BUCKET(COLLATE('a','und:ci'), [COLLATE('b','fr:ci')])",
            "Collation conflict: \"fr:ci\" vs. \"und:ci\". Collation on argument 2 (\"fr:ci\") \
             in function RANGE_BUCKET is not compatible with other arguments at [1:8]",
        ),
        (
            "SELECT GREATEST(COLLATE('a','en:ci'), COLLATE('b','fr:ci'))",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") \
             in function GREATEST is not compatible with other arguments at [1:8]",
        ),
        (
            "SELECT PARSE_TIMESTAMP(COLLATE('%Y','und:ci'), COLLATE('2020','fr:ci'))",
            "Collation 'fr:ci' in collate function is not supported.",
        ),
    ]);
}

#[test]
fn array_includes_is_refused_once_its_statement_resolves() {
    // The unpositioned refusal reads every call of the family, dead code included, and any
    // resolver error wins over it.
    assert_outcomes(&[
        (
            "SELECT ARRAY_INCLUDES(['a'], 'b')",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "SELECT array_includes([1], 2)",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "SELECT ARRAY_INCLUDES(['y'], COLLATE('Y', 'und:ci'))",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "SELECT ARRAY_INCLUDES_ANY(['a'], ['b'])",
            "Function ARRAY_INCLUDES_ANY is not yet implemented.",
        ),
        (
            "SELECT ARRAY_INCLUDES_ALL(['a'], ['b'])",
            "Function ARRAY_INCLUDES_ALL is not yet implemented.",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS e WHERE FALSE AND ARRAY_INCLUDES([1], e)",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "SELECT ARRAY_INCLUDES([1], 1), nosuchcolumn",
            "Unrecognized name: nosuchcolumn at [1:32]",
        ),
        (
            "SELECT SAFE.ARRAY_INCLUDES([1], 1)",
            "Function ARRAY_INCLUDES does not support SAFE error mode at [1:8]",
        ),
        (
            "SELECT ARRAY_INCLUDES([1], 1), ARRAY_IS_DISTINCT([1.0])",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "CREATE VIEW v2 AS SELECT ARRAY_INCLUDES([1], 1) AS a",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn a_lambda_argument_is_refused_before_collation_rules() {
    // The collation tables are keyed by function name, where upstream keys them by signature;
    // ARRAY_INCLUDES's lambda overload must stay unmatchable for the two to agree.
    assert_outcomes(&[(
        "SELECT ARRAY_INCLUDES([COLLATE('a','und:ci')], e -> e = 'x')",
        "Lambda is not supported at [1:48]",
    )]);
}

#[test]
fn the_array_constructors_sql_name_is_the_bracketed_form() {
    assert_outcomes(&[
        (
            "SELECT [COLLATE('a','en:ci'), COLLATE('b','fr:ci')]",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") \
             in function ARRAY[...] is not compatible with other arguments at [1:8]",
        ),
        (
            "SELECT ARRAY<STRING>[COLLATE('a','en:ci'), COLLATE('b','fr:ci')]",
            "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") \
             in function ARRAY[...] is not compatible with other arguments at [1:8]",
        ),
    ]);
}

#[test]
fn is_distinct_from_is_the_one_comparison_und_ci_is_refused_on() {
    // The refusal is unpositioned, so a product rule: it exempts a stored view body, and BigQuery
    // checks it before the COLLATE calls in its arguments (dry runs, 2026-12-06).
    assert_outcomes(&[
        (
            "SELECT COLLATE('a','und:ci') IS DISTINCT FROM COLLATE('A','und:ci')",
            "Function '$is_distinct_from' with collation 'und:ci' is not supported.",
        ),
        (
            "SELECT COLLATE('a','und:ci') < COLLATE('B','und:ci')",
            ACCEPTED,
        ),
        (
            "SELECT COLLATE('a','und:ci') != COLLATE('A','und:ci')",
            ACCEPTED,
        ),
        ("SELECT COLLATE('a','und:ci') LIKE 'A'", ACCEPTED),
        (
            "SELECT COLLATE('a','und:ci') IN (COLLATE('A','und:ci'))",
            ACCEPTED,
        ),
        (
            "SELECT COLLATE('a','und:ci') BETWEEN COLLATE('A','und:ci') AND \
             COLLATE('B','und:ci')",
            ACCEPTED,
        ),
        (
            "CREATE VIEW v AS SELECT COLLATE('a','und:ci') IS DISTINCT FROM \
             COLLATE('A','und:ci') AS c",
            ACCEPTED,
        ),
        (
            "SELECT COLLATE('a','binary') IS DISTINCT FROM COLLATE('A','binary')",
            "Function '$is_distinct_from' with collation 'binary' is not supported.",
        ),
    ]);
    // Unmeasured: the negated spelling names the operator that was written.
    assert_outcomes(&[(
        "SELECT COLLATE('a','und:ci') IS NOT DISTINCT FROM COLLATE('A','und:ci')",
        "Function '$is_not_distinct_from' with collation 'und:ci' is not supported.",
    )]);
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
    // dry run of 2026-07-31
    assert_outcomes(&[(
        "SELECT 1 FROM (SELECT COLLATE('a', 'und:ci') AS k) a \
         JOIN (SELECT COLLATE('b', '') AS k) b USING (k)",
        ACCEPTED,
    )]);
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
fn a_merge_conflict_names_the_incoming_collation_first_except_under_in() {
    // dry runs against bigquerytest-503519, 2026-07-31. A set operation or a call merges each
    // item into the result, naming the incoming collation first; IN merges the subquery
    // column first. An array argument's sentence shows its merged annotation, and blame on an
    // ARRAY_FIRST or OFFSET result lands on the enclosing call.
    #[rustfmt::skip]
    let replies = [
        ("SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT COLLATE('b','fr:ci')",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of set operation scan at [1:1]"),
        ("SELECT COLLATE('a','fr:ci') AS k UNION ALL SELECT COLLATE('b','en:ci')",
         "Collation conflict: \"en:ci\" vs. \"fr:ci\"; in column 1, item 2 of set operation scan at [1:1]"),
        ("SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT COLLATE('b','en:ci') UNION ALL SELECT COLLATE('c','fr:ci')",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 3 of set operation scan at [1:1]"),
        ("SELECT COLLATE('a','en:ci') IN (SELECT COLLATE('b','fr:ci'))",
         "Collation conflict: \"en:ci\" vs. \"fr:ci\". Collation for IN operator is different on input expr (\"en:ci\") and subquery column (\"fr:ci\") at [1:33]"),
        ("SELECT COLLATE('a','fr:ci') IN (SELECT COLLATE('b','en:ci'))",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation for IN operator is different on input expr (\"fr:ci\") and subquery column (\"en:ci\") at [1:33]"),
        ("SELECT CONCAT(COLLATE('a','en:ci'), COLLATE('b','fr:ci'))",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function CONCAT is not compatible with other arguments at [1:8]"),
        ("SELECT CONCAT(COLLATE('a','fr:ci'), COLLATE('b','en:ci'))",
         "Collation conflict: \"en:ci\" vs. \"fr:ci\". Collation on argument 2 (\"en:ci\") in function CONCAT is not compatible with other arguments at [1:8]"),
        ("SELECT COLLATE('a','en:ci') IN UNNEST([COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function IN UNNEST is not compatible with other arguments at [1:29]"),
        ("SELECT COLLATE('a','en:ci') LIKE ANY UNNEST([COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function LIKE ANY UNNEST is not compatible with other arguments at [1:29]"),
        ("SELECT COLLATE('a','en:ci') LIKE ALL UNNEST([COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function LIKE ALL UNNEST is not compatible with other arguments at [1:29]"),
        ("SELECT COLLATE('a','en:ci') NOT LIKE ANY UNNEST([COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function NOT LIKE ANY UNNEST is not compatible with other arguments at [1:33]"),
        ("SELECT COLLATE('a','en:ci') NOT LIKE ALL UNNEST([COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function NOT LIKE ALL UNNEST is not compatible with other arguments at [1:33]"),
        ("SELECT RANGE_BUCKET(COLLATE('a','en:ci'), [COLLATE('b','fr:ci')])",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function RANGE_BUCKET is not compatible with other arguments at [1:8]"),
        ("SELECT ARRAY_TO_STRING([COLLATE('a','en:ci')], COLLATE(',','fr:ci'))",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function ARRAY_TO_STRING is not compatible with other arguments at [1:8]"),
        ("SELECT ARRAY_FIRST([COLLATE('a','en:ci')]) = COLLATE('b','fr:ci')",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function = is not compatible with other arguments at [1:8]"),
        ("SELECT [COLLATE('a','en:ci')][OFFSET(0)] = COLLATE('b','fr:ci')",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function = is not compatible with other arguments at [1:8]"),
    ];
    assert_outcomes(&replies);
}

#[test]
fn a_recursive_scan_has_its_own_collation_conflict_sites() {
    // dry runs against bigquerytest-503519, 2026-07-31. The seeds' inner set operation and the
    // recursive scan's merge raise `item N` sentences at the set operation's first input; a
    // side with no collation survives the merge and fails the later equality loop instead,
    // which prints raw annotation maps at the recursive term. Every column merges before any
    // compares, so a column-2 merge conflict outranks a column-1 inequality.
    #[rustfmt::skip]
    let replies = [
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
        ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT COLLATE(x,'und:ci') FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"null\" vs. \"{Collation:\"und:ci\"}\"; in column 1 of recursive scan at [1:48]"),
        ("WITH RECURSIVE r AS (SELECT 1 AS n, COLLATE('a','und:ci') AS x UNION ALL SELECT n+1, 'b' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 2 of recursive scan at [1:74]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION DISTINCT SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:71]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL (SELECT 'b' FROM r WHERE false)) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:67]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT COLLATE('b','und:ci') UNION ALL SELECT 'c' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:105]"),
        ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT 'b' UNION ALL SELECT COLLATE(x,'und:ci') FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"null\" vs. \"{Collation:\"und:ci\"}\"; in column 1 of recursive scan at [1:69]"),
        ("WITH RECURSIVE r AS (SELECT [COLLATE('a','und:ci')] AS x UNION ALL SELECT ['b'] FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"<{Collation:\"und:ci\"}>\" vs. \"null\"; in column 1 of recursive scan at [1:68]"),
        ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','und:ci') AS f, 1 AS g) AS x UNION ALL SELECT STRUCT('b' AS f, 2 AS g) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"<{Collation:\"und:ci\"},_>\" vs. \"null\"; in column 1 of recursive scan at [1:87]"),
        ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','und:ci') AS f, 'z' AS g) AS x UNION ALL SELECT STRUCT('b' AS f, 'y' AS g) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"<{Collation:\"und:ci\"},_>\" vs. \"null\"; in column 1 of recursive scan at [1:89]"),
        ("WITH RECURSIVE r AS (SELECT STRUCT('a' AS f, COLLATE('b','und:ci') AS g) AS x UNION ALL SELECT STRUCT(COLLATE('c','und:ci') AS f, 'd' AS g) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"<_,{Collation:\"und:ci\"}>\" vs. \"<{Collation:\"und:ci\"},_>\"; in column 1 of recursive scan at [1:89]"),
        ("CREATE VIEW sq_scratch.v_collrec AS WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:102]"),
        ("CREATE TABLE sq_scratch.t_collrec AS WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:103]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','en:ci') AS x UNION ALL SELECT COLLATE(x,'fr:ci') FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
        ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','en:ci') AS f) AS x UNION ALL SELECT STRUCT(COLLATE('b','fr:ci') AS f) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
        ("WITH RECURSIVE r AS (SELECT [COLLATE('a','en:ci')] AS x UNION ALL SELECT [COLLATE('b','fr:ci')] FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS p, COLLATE('b','en:ci') AS q UNION ALL SELECT 'c', COLLATE(q,'fr:ci') FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 2, item 2 of recursive scan at [1:22]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','en:ci') AS x UNION ALL SELECT COLLATE('b','fr:ci') UNION ALL SELECT x FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of set operation scan at [1:22]"),
        ("WITH w AS (SELECT COLLATE('a','en:ci') AS x) SELECT CONCAT(x, COLLATE('b','fr:ci')) FROM w",
         "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function CONCAT is not compatible with other arguments at [1:53]"),
        ("WITH w AS (SELECT COLLATE('a','und:ci') AS x) SELECT CONCAT(x, COLLATE('b','binary')) FROM w",
         "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 (\"binary\") in function CONCAT is not compatible with other arguments at [1:54]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT x FROM r WHERE false) SELECT * FROM r",
         ACCEPTED),
        ("WITH w AS (SELECT COLLATE('a','und:ci') AS x) SELECT x FROM w",
         ACCEPTED),
    ];
    assert_outcomes(&replies);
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
fn an_explicit_cast_ends_its_operands_collation() {
    // dry runs against bigquerytest-503519, 2026-07-31. A cast is elided only when types and
    // annotations both match, and a kept cast takes no collation from its input; the
    // unpositioned sentences are the post-resolver collation-spec rule, so the resolver
    // accepted those rows.
    #[rustfmt::skip]
    let replies = [
        ("SELECT CONCAT(COLLATE('a','und:ci'), COLLATE('b','binary'))",
         "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 (\"binary\") in function CONCAT is not compatible with other arguments at [1:8]"),
        ("SELECT CONCAT(CAST(COLLATE('a','und:ci') AS STRING), COLLATE('b','binary'))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT(SAFE_CAST(COLLATE('a','und:ci') AS STRING), COLLATE('b','binary'))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CAST(COLLATE('a','und:ci') AS STRING) = COLLATE('b','binary')",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT(CAST(COLLATE('a','und:ci') AS STRING), CAST(COLLATE('b','binary') AS STRING))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT(CAST(CAST(COLLATE('a','en:ci') AS STRING) AS STRING), COLLATE('b','fr:ci'))",
         "Collation 'en:ci' in collate function is not supported."),
        ("SELECT CONCAT(CAST([COLLATE('a','und:ci')][OFFSET(0)] AS STRING), COLLATE('b','binary'))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT(COALESCE(CAST(COLLATE('a','und:ci') AS STRING)), COLLATE('b','binary'))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT((SELECT CAST(COLLATE('a','und:ci') AS STRING)), COLLATE('b','binary'))",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CAST([COLLATE('a','und:ci')] AS ARRAY<STRING>)[OFFSET(0)] = COLLATE('b','binary')",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CAST(STRUCT(COLLATE('a','und:ci') AS f) AS STRUCT<f STRING>).f = COLLATE('b','binary')",
         "Collation 'binary' in collate function is not supported."),
        ("SELECT CONCAT(CAST(COLLATE('a','en:ci') AS STRING COLLATE 'en:ci'), COLLATE('b','fr:ci'))",
         "Type with collation name is not supported in cast at [1:51]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT CAST(x AS STRING) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
        ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT COALESCE(CAST(x AS STRING)) FROM r WHERE false) SELECT * FROM r",
         "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
        ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT CAST(COLLATE('b','und:ci') AS STRING) FROM r WHERE false) SELECT * FROM r",
         ACCEPTED),
        ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT SAFE_CAST(COLLATE('b','und:ci') AS STRING) FROM r WHERE false)SELECT * FROM r",
         ACCEPTED),
        ("WITH RECURSIVE r AS (SELECT CAST(COLLATE('a','und:ci') AS STRING) AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         ACCEPTED),
    ];
    assert_outcomes(&replies);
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
fn a_nested_clustering_column_is_refused_for_its_type_whatever_its_collation() {
    // dry runs of 2026-08-08
    #[rustfmt::skip]
    let replies = [
        ("CREATE TABLE t (x STRING COLLATE 'und:ci') CLUSTER BY x",
         "Fields specified for clustering cannot have collation. Invalid field: x."),
        ("CREATE TABLE t (x ARRAY<STRING>) CLUSTER BY x",
         "CLUSTER BY columns may only have simple types, but column x has type ARRAY<STRING>"),
        ("CREATE TABLE t (x ARRAY<STRING COLLATE ''>) CLUSTER BY x",
         "CLUSTER BY columns may only have simple types, but column x has type ARRAY<STRING>"),
        ("CREATE TABLE t (x STRUCT<a STRING COLLATE ''>) CLUSTER BY x",
         "CLUSTER BY columns may only have simple types, but column x has type STRUCT<a STRING>"),
        ("CREATE TABLE t (x STRUCT<a STRING COLLATE 'und:ci'>) CLUSTER BY x",
         "CLUSTER BY columns may only have simple types, but column x has type STRUCT<a STRING>"),
    ];
    assert_outcomes(&replies);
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

const RESERVED_PARTITION: &str = "Invalid field name \"_partition_zz\". Field names are not \
    allowed to start with the (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, \
    _ROW_TIMESTAMP, __ROOT__, _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_";

const AGGREGATION_THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD must query at least one \
    table with privacy policy or specify threshold and privacy_unit_column options.";

#[test]
fn an_unsupported_ddl_collation_is_reported_between_shape_and_naming_rules() {
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT AS VALUE COLLATE('a','binary')",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') CLUSTER BY UPPER(x)",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', PRIMARY KEY (x))",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for \
                   a CREATE TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', \
                  y ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'y'. NULL arrays are always \
                   stored as an empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', `bad!name` INT64)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', _partition_zz INT64)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') CLUSTER BY x, x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', y BYTES) \
                  CLUSTER BY y",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (a STRING COLLATE 'binary', b STRING, \
                  c STRING, d STRING, e STRING) CLUSTER BY a, b, c, d, e",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', \
                  PRIMARY KEY () NOT ENFORCED)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE(name,'binary') AS x \
                  FROM sq_scratch.gt_person TABLESAMPLE SYSTEM (10 ROWS)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT SAFE.COUNT(*) AS c, \
                  COLLATE('a','binary') AS x FROM (SELECT 1 AS y)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT ARRAY_AGG(DISTINCT y) OVER () AS a, \
                  COLLATE('b','binary') AS x FROM (SELECT 1 AS y)",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'und:ci', \
                  y STRING COLLATE 'binary') CLUSTER BY x",
            "Collation 'binary' is unsupported.",
        ),
    ]);
}

#[test]
fn an_unsupported_collate_call_is_reported_between_ddl_and_naming_rules() {
    assert_outcomes(&[
        (
            "SELECT COLLATE(name,'binary') FROM sq_scratch.gt_person \
                  TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "SELECT SAFE.COUNT(*), COLLATE('a','binary') FROM (SELECT 1 AS x)",
            "SAFE is unsupported with aggregate function $count_star",
        ),
        (
            "SELECT COUNT(DISTINCT s), COLLATE('a','binary') \
                  FROM (SELECT STRUCT(1 AS a) AS s)",
            "Aggregate functions with DISTINCT cannot be used with arguments of \
                   type STRUCT",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (`bad!name` STRING) \
                  AS SELECT 'a' AS `bad!name` FROM (SELECT COLLATE('b','binary') AS c)",
            "Illegal field name: bad!name",
        ),
        (
            "SELECT AS VALUE COLLATE('a','binary')",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT COLLATE('a','binary') AS `bad!name`",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT ARRAY_AGG(DISTINCT y) OVER (), COLLATE('a','binary') \
                  FROM (SELECT 1 AS y)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x BYTES) CLUSTER BY x \
                  AS SELECT CAST('a' AS BYTES) AS x FROM (SELECT COLLATE('b','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (_partition_zz STRING) \
                  AS SELECT 'a' AS _partition_zz FROM (SELECT COLLATE('b','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING, PRIMARY KEY () NOT ENFORCED) \
                  AS SELECT 'a' AS x FROM (SELECT COLLATE('b','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa') \
                  AS SELECT COLLATE('b','bb') AS x FROM (SELECT COLLATE('c','cc') AS z)",
            "Collation 'aa' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING) \
                  AS SELECT COLLATE('a','binary') AS x FROM (SELECT 1)",
            "Collation 'binary' in collate function is not supported.",
        ),
    ]);
}

#[test]
fn a_view_body_allows_collate_calls_off_its_output() {
    assert_outcomes(&[
        (
            "SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT LENGTH(COLLATE('a','binary')) AS x",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS x FROM (SELECT 1 AS y) WHERE COLLATE('a','binary') = 'z'",
            ACCEPTED,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS SELECT COLLATE('a','binary') AS x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_x22_t AS \
                  SELECT 1 AS x FROM (SELECT 1 AS y) WHERE COLLATE('a','binary') = 'z'",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT AS VALUE STRUCT(1 AS a) FROM (SELECT COLLATE('a','binary') AS c)",
            "CREATE VIEW AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT name AS x FROM sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS), \
                  (SELECT COLLATE('a','binary') AS c)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT COLLATE('a','aa') AS x FROM (SELECT COLLATE('b','bb') AS c)",
            "Collation 'aa' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS `bad!name` FROM (SELECT COLLATE('a','binary') AS c)",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v (`bad!name`) AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT WITH AGGREGATION_THRESHOLD COUNT(*) AS c \
                  FROM (SELECT 1 AS uid, COLLATE('a','binary') AS z)",
            AGGREGATION_THRESHOLD,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v AS \
                  SELECT 1 AS _partition_zz FROM (SELECT COLLATE('a','binary') AS c)",
            RESERVED_PARTITION,
        ),
        (
            "CREATE VIEW sq_scratch.zz_x22_v (_partition_zz) AS \
                  SELECT 1 AS x FROM (SELECT COLLATE('a','binary') AS c)",
            RESERVED_PARTITION,
        ),
    ]);
}

#[test]
fn resolver_collation_errors_are_reported_before_an_unsupported_collation_name() {
    assert_outcomes(&[
        (
            "SELECT 1 FROM (SELECT COLLATE('a','und:ci') AS k) a \
                  JOIN (SELECT COLLATE('b','binary') AS k) b USING (k)",
            "Column 'k' in USING has types that do not support equality comparison: \
                   STRING at [1:103]",
        ),
        (
            "SELECT 1 FROM (SELECT COLLATE('a','en:ci') AS k) a \
                  JOIN (SELECT COLLATE('b','fr:ci') AS k) b USING (k)",
            "Column 'k' in USING has types that do not support equality comparison: \
                   STRING at [1:101]",
        ),
        (
            "SELECT 1 FROM (SELECT COLLATE('a','binary') AS k) a \
                  JOIN (SELECT COLLATE('b','binary') AS k) b USING (k)",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT COLLATE('a','binary') = COLLATE('b','und:ci')",
            "Collation conflict: \"und:ci\" vs. \"binary\". Collation on argument 2 \
                   (\"und:ci\") in function = is not compatible with other arguments at [1:8]",
        ),
        (
            "SELECT SUM(COLLATE('a','binary'))",
            "No matching signature for aggregate function SUM\n  \
                   Argument types: STRING\n  Signature: SUM(INT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INT64\n  \
                   Signature: SUM(FLOAT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
                   Signature: SUM(NUMERIC)\n    \
                   Argument 1: Unable to coerce type STRING to expected type NUMERIC\n  \
                   Signature: SUM(BIGNUMERIC)\n    \
                   Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC\n  \
                   Signature: SUM(INTERVAL)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INTERVAL \
                   at [1:8]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary', x STRING)",
            "Duplicate column name x in CREATE TABLE at [1:60]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x INT64 COLLATE 'binary')",
            "COLLATE can only be applied to columns or expressions of type STRING, \
                   but was applied to INT64 at [1:41]",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'binary') \
                  OPTIONS(zzz_nope = 1)",
            "Unknown option: zzz_nope at [1:68]",
        ),
    ]);
}

#[test]
fn ddl_reports_its_last_unsupported_collation() {
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa', y STRING COLLATE 'bb', \
                  z STRING COLLATE 'cc')",
            "Collation 'cc' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRING COLLATE 'aa', y STRING COLLATE 'bb') \
                  DEFAULT COLLATE 'cc'",
            "Collation 'cc' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x STRUCT<a STRING COLLATE 'aa', \
                  b STRING COLLATE 'bb'>)",
            "Collation 'bb' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x ARRAY<STRING COLLATE 'aa'>)",
            "Collation 'aa' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 (x INT64) DEFAULT COLLATE 'binary'",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE('a','aa') AS p, \
                  COLLATE('b','bb') AS q",
            "Collation 'bb' is unsupported.",
        ),
        (
            "CREATE VIEW sq_scratch.zz_v39 AS SELECT COLLATE('a','aa') AS p, \
                  COLLATE('b','bb') AS q",
            "Collation 'bb' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT STRUCT(COLLATE('a','binary') AS f) AS s",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_w39 AS SELECT [COLLATE('a','binary')] AS s",
            "Collation 'binary' is unsupported.",
        ),
        (
            "SELECT COLLATE('a','aa'), COLLATE('b','bb'), COLLATE('c','cc')",
            "Collation 'aa' in collate function is not supported.",
        ),
        (
            "SELECT COLLATE(COLLATE('a','aa'), 'bb')",
            "Collation 'bb' in collate function is not supported.",
        ),
        (
            "SELECT COLLATE('b','bb') FROM (SELECT COLLATE('a','aa') AS z)",
            "Collation 'aa' in collate function is not supported.",
        ),
        (
            "SELECT x FROM (SELECT COLLATE('a','aa') AS x) WHERE COLLATE('b','bb') = 'z'",
            "Collation 'aa' in collate function is not supported.",
        ),
        (
            "SELECT (SELECT COLLATE('a','aa')), COLLATE('b','bb')",
            "Collation 'aa' in collate function is not supported.",
        ),
    ]);
}
