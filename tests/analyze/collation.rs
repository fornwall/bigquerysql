use super::{
    ACCEPTED_OUTRIGHT, assert_replies_against, assert_service_replies, catalog, err, message,
    resolved, udf_stub::StubFunction,
};
use bigquerysql::analyze;
use bigquerysql::{
    Analysis, AnalysisKind, Column, Error, SimpleCatalog, SimpleTable, Span, Type,
    catalog::{UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature},
    resolved as r,
    resolved::ArgumentCardinality,
    resolved::visit::{Node, Visitable},
    types::Collation,
};

#[test]
fn a_collated_argument_reaches_a_user_defined_function_the_service_accepts_it_on() {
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
    assert!(
        analyze("SELECT jsf(COLLATE('a', 'und:ci'))", &catalog).is_ok(),
        "`CREATE TEMP FUNCTION jsf(x STRING) RETURNS STRING LANGUAGE js AS \"return x;\"; \
         SELECT jsf(COLLATE('a','und:ci'))` was accepted outright (dry run 2026-08-28), so the \
         collation rule the service applies to builtins does not reach a user-defined call. \
         Upstream disagrees, and knowingly: ResolveCreateFunctionStatement sets \
         `rejects_collation` on every non-SQL function signature once FEATURE_COLLATION_SUPPORT \
         is on, which is why the `language` rows of \
         compliance/tests/upstream_analyze/cases.txt are KNOWN TREE-DIFFERS rather \
         than porting work"
    );
    assert_eq!(
        err("SELECT REGEXP_CONTAINS(COLLATE('a', 'und:ci'), 'a')").bigquery_string(),
        "Collation is not allowed on argument 1 (\"und:ci\"). Use COLLATE(arg, '') to remove \
         collation at [1:8]",
        "the same collated argument to a builtin that rejects collation is refused, so the \
         acceptance above is the rule not reaching a UDF rather than collation being off; the \
         dry run answered this sentence, position and all"
    );
}

#[test]
fn bigquery_rejects_the_inline_order_by_collate_suffix() {
    assert!(resolved("SELECT x FROM t ORDER BY x").contains("OrderByScan"));
    assert_eq!(
        err("SELECT x, ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci') \
             FROM UNNEST(['a']) AS x",)
        .upstream_string(),
        "ERROR: COLLATE is not supported [at 1:41]",
    );
}

#[test]
fn a_catalog_collation_no_sql_wrote_reaches_neither_collation_rule() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "collated",
        vec![Column::new("b", Type::String).with_collation(Collation::named("binary"))],
    ));
    for sql in [
        "CREATE TABLE t2 AS SELECT b FROM collated",
        "CREATE VIEW v2 AS SELECT b FROM collated",
        "CREATE TABLE t2 AS SELECT CONCAT(b, 'x') AS c FROM collated",
        "SELECT b FROM collated",
    ] {
        assert!(
            analyze(sql, &catalog).is_ok(),
            "`{sql}` — a *written* spec is refusable, a collation the SQL did not name is not; \
             upstream accepts all four and the service cannot be asked, having no catalog \
             collation called `binary`"
        );
    }
    assert_eq!(
        analyze(
            "CREATE TABLE t2 AS SELECT COLLATE(b, 'binary') AS c FROM collated",
            &catalog
        )
        .unwrap_err()
        .message(),
        "Collation 'binary' is unsupported.",
        "`CREATE TABLE sq_scratch.zz_w39 AS SELECT COLLATE('a','binary') AS x` answered \
         exactly this (dry run 2026-07-31)"
    );
}

#[test]
fn a_lone_temporary_table_wants_a_script_before_its_collation_is_judged() {
    for sql in [
        "CREATE TEMP TABLE zz_tmp (x STRING COLLATE 'binary')",
        "CREATE TEMP TABLE zz_tmp AS SELECT COLLATE('a','binary') AS x",
    ] {
        assert_eq!(
            analyze(sql, &catalog()).unwrap_err().message(),
            "Use of CREATE TEMPORARY TABLE requires a script or session",
            "`{sql}` answered this as a dry run on 2026-07-31, as the collation-free form does",
        );
    }
}

#[test]
fn the_collation_specs_bigquery_has_are_exactly_the_empty_one_and_und_ci() {
    for (sql, reply) in [
        ("SELECT COLLATE('a', '')", None),
        ("SELECT COLLATE('a', 'und:ci')", None),
        (
            "SELECT COLLATE('a', 'binary')",
            Some("Collation 'binary' in collate function is not supported."),
        ),
        ("CREATE TABLE tt (x STRING COLLATE '')", None),
        ("CREATE TABLE tt (x STRING COLLATE 'und:ci')", None),
        (
            "CREATE TABLE tt (x STRING COLLATE 'binary')",
            Some("Collation 'binary' is unsupported."),
        ),
        ("CREATE TABLE tt (x STRING) DEFAULT COLLATE ''", None),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE 'binary'",
            Some("Collation 'binary' is unsupported."),
        ),
        ("CREATE SCHEMA ds DEFAULT COLLATE ''", None),
        (
            "CREATE SCHEMA ds DEFAULT COLLATE 'binary'",
            Some("Collation 'binary' is unsupported."),
        ),
        ("CREATE SCHEMA ds DEFAULT COLLATE 'und:ci'", None),
        (
            "SELECT COLLATE('a', 'en:ci')",
            Some("Collation 'en:ci' in collate function is not supported."),
        ),
        (
            "SELECT COLLATE('a', 'zzz_not_a_collation')",
            Some("Collation 'zzz_not_a_collation' in collate function is not supported."),
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE 'en:ci')",
            Some("Collation 'en:ci' is unsupported."),
        ),
    ] {
        let answer = analyze(sql, &catalog());
        match reply {
            None => assert!(
                answer.is_ok(),
                "`{sql}` is one the service accepts outright (dry run 2026-07-31): `''` and \
                 `und:ci` are the whole collation-spec domain BigQuery has"
            ),
            Some(reply) => {
                let error = answer.expect_err("the service rejects this");
                assert_eq!(
                    error.message(),
                    reply,
                    "`{sql}` — the service's reply verbatim (dry run 2026-07-31); the refusal \
                     is worded differently at the two sites"
                );
                assert_eq!(
                    error.span(),
                    None,
                    "`{sql}` — the service's reply carries no `at [L:C]`, so neither may ours"
                );
                assert!(
                    matches!(
                        error,
                        Error::Analysis {
                            kind: AnalysisKind::ProductRestriction,
                            ..
                        }
                    ),
                    "`{sql}` — a rule of BigQuery's own validator, not a GoogleSQL gate"
                );
            }
        }
    }
    for sql in [
        "CREATE TABLE tt (x STRING COLLATE 'binary', \
         FOREIGN KEY (x) REFERENCES gt_person(name) NOT ENFORCED)",
        "CREATE TABLE tt (x STRING, \
         FOREIGN KEY (x) REFERENCES gt_person(name) NOT ENFORCED) \
         AS SELECT COLLATE('a','binary') AS x",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "`{sql}` — an unanswered foreign key outranks both collation sentences at the \
             service, which answered `Table sq_scratch.gt_person does not have Primary Key \
             constraints` for each (dry runs 2026-07-31), so both rules stand down"
        );
    }
}

#[test]
fn an_empty_column_collation_overrides_the_tables_default_rather_than_inheriting_it() {
    for (sql, accepted) in [
        (
            "CREATE TABLE tt (x STRING COLLATE 'und:ci') CLUSTER BY x",
            false,
        ),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            false,
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE '') DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            true,
        ),
        ("CREATE TABLE tt (x STRING COLLATE '') CLUSTER BY x", true),
        (
            "CREATE TABLE tt (x STRING) DEFAULT COLLATE '' CLUSTER BY x",
            true,
        ),
        (
            "CREATE TABLE tt (x STRING COLLATE 'und:ci') DEFAULT COLLATE '' CLUSTER BY x",
            false,
        ),
    ] {
        let answer = analyze(sql, &catalog());
        assert_eq!(
            answer.is_ok(),
            accepted,
            "`{sql}` — dry runs of 2026-07-31 answered `Fields specified for clustering \
             cannot have collation. Invalid field: x.` for every refused row and accepted \
             the rest; an explicit `COLLATE ''` on a column beats the table default"
        );
    }
}

#[test]
fn the_array_includes_family_is_the_one_place_a_collation_conflict_names_its_argument() {
    assert_service_replies(&[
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
fn the_array_includes_family_is_refused_only_once_its_statement_resolves() {
    #[rustfmt::skip]
    // dry runs against bigquerytest-503519, 2026-08-24: the refusal is unpositioned and reads every
    // call of the family, dead code included, and a resolver error anywhere wins over all of them
    assert_service_replies(
        &[
            (
                "SELECT ARRAY_INCLUDES(['a'], 'b')",
                "Function ARRAY_INCLUDES is not yet implemented.",
            ),
            ("SELECT array_includes([1], 2)", "Function ARRAY_INCLUDES is not yet implemented."),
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
            ("CREATE VIEW v2 AS SELECT ARRAY_INCLUDES([1], 1) AS a", ACCEPTED_OUTRIGHT),
        ],
    );
}

#[test]
fn a_lambda_argument_never_reaches_the_name_keyed_collation_tables() {
    assert_eq!(
        err("SELECT ARRAY_INCLUDES([COLLATE('a','und:ci')], e -> e = 'x')").bigquery_string(),
        "Lambda is not supported at [1:48]",
        "`uses_array_element` and `uses_operation_collation` in \
         `analyzer/functions/mod.rs` are keyed by function name where upstream keys both by \
         *signature*, and ARRAY_INCLUDES is the only builtin whose two overloads disagree \
         about them. An inline lambda is refused while the arguments are resolved, before any \
         signature is matched, so the lambda overload is unmatchable and the two keyings \
         cannot part"
    );
}

#[test]
fn the_array_constructors_sql_name_is_the_bracketed_form() {
    assert_service_replies(&[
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
    #[rustfmt::skip]
    // dry runs against bigquerytest-503519, 2026-08-26: the refusal carries no position, so it is a
    // product rule and not a resolver one, and every other comparison operator over the same
    // collated operands is accepted
    assert_service_replies(
        &[
            (
                "SELECT COLLATE('a','und:ci') IS DISTINCT FROM COLLATE('A','und:ci')",
                "Function '$is_distinct_from' with collation 'und:ci' is not supported.",
            ),
            ("SELECT COLLATE('a','und:ci') < COLLATE('B','und:ci')", ACCEPTED_OUTRIGHT),
            ("SELECT COLLATE('a','und:ci') != COLLATE('A','und:ci')", ACCEPTED_OUTRIGHT),
            ("SELECT COLLATE('a','und:ci') LIKE 'A'", ACCEPTED_OUTRIGHT),
            ("SELECT COLLATE('a','und:ci') IN (COLLATE('A','und:ci'))", ACCEPTED_OUTRIGHT),
            (
                "SELECT COLLATE('a','und:ci') BETWEEN COLLATE('A','und:ci') AND \
                 COLLATE('B','und:ci')",
                ACCEPTED_OUTRIGHT,
            ),
        ],
    );
}

#[test]
fn a_stored_view_body_is_exempt_from_the_distinct_from_refusal() {
    // dry run against bigquerytest-503519, 2026-08-26: `CREATE VIEW sq_scratch.v_collate_distinct
    // AS SELECT COLLATE('a','und:ci') IS DISTINCT FROM COLLATE('A','und:ci') AS c` is accepted,
    // where the same comparison written as a query is refused
    assert_service_replies(&[(
        "CREATE VIEW v AS SELECT COLLATE('a','und:ci') IS DISTINCT FROM \
             COLLATE('A','und:ci') AS c",
        ACCEPTED_OUTRIGHT,
    )]);
}

#[test]
fn the_refusal_names_the_operator_that_was_written() {
    assert_eq!(
        err("SELECT COLLATE('a','und:ci') IS NOT DISTINCT FROM COLLATE('A','und:ci')")
            .bigquery_string(),
        "Function '$is_not_distinct_from' with collation 'und:ci' is not supported.",
        "the service was asked about `$is_distinct_from` only; the negated spelling is this \
         rule reading the operator that was written, not a measured reply"
    );
}

#[test]
fn an_unsupported_collation_name_answers_before_the_distinct_from_rule() {
    // dry run against bigquerytest-503519, 2026-08-26
    assert_service_replies(&[(
        "SELECT COLLATE('a','binary') IS DISTINCT FROM COLLATE('A','binary')",
        "Collation 'binary' in collate function is not supported.",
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
fn an_array_scan_element_column_carries_the_arrays_element_collation() {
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
        assert_eq!(array_scan_columns(sql).0, expected, "{sql}");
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
                assert!(computed.expr.value_collation().is_specified(), "{sql}");
                assert_eq!(
                    computed.column.collation,
                    computed.expr.value_collation(),
                    "the intermediate column must preserve the scalar or nested annotation \
                     that grouping, HAVING and aggregate arguments read: {sql}",
                );
            }
        }
        assert!(found, "the query must exercise precomputation: {sql}");
    }
}

#[test]
fn a_match_recognize_partition_key_and_measure_keep_their_collation() {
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
        assert_eq!(
            operation,
            Some(Collation::UndCi),
            "BigQuery executed `{sql}` on 2026-10-14 and returned eq = true, so the comparison \
             of the MATCH_RECOGNIZE output column with 'a' is case-insensitive: the measure and \
             the partition key both carry the und:ci their input computed",
        );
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
    assert_replies_against(
        &catalog,
        &[
            ("SELECT CONCAT(b, u) FROM coll_t", ACCEPTED_OUTRIGHT),
            ("SELECT CONCAT(u, b) FROM coll_t", ACCEPTED_OUTRIGHT),
            ("SELECT b = u FROM coll_t", ACCEPTED_OUTRIGHT),
            (
                "SELECT 1 FROM coll_t JOIN (SELECT COLLATE('x', 'und:ci') AS b) s USING (b)",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::bigquery_string,
    );
    // dry run of 2026-07-31
    assert_service_replies(&[(
        "SELECT 1 FROM (SELECT COLLATE('a', 'und:ci') AS k) a \
         JOIN (SELECT COLLATE('b', '') AS k) b USING (k)",
        ACCEPTED_OUTRIGHT,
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
    assert_service_replies(&replies);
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
         ACCEPTED_OUTRIGHT),
        ("WITH w AS (SELECT COLLATE('a','und:ci') AS x) SELECT x FROM w",
         ACCEPTED_OUTRIGHT),
    ];
    assert_service_replies(&replies);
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
         ACCEPTED_OUTRIGHT),
        ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT SAFE_CAST(COLLATE('b','und:ci') AS STRING) FROM r WHERE false)SELECT * FROM r",
         ACCEPTED_OUTRIGHT),
        ("WITH RECURSIVE r AS (SELECT CAST(COLLATE('a','und:ci') AS STRING) AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
         ACCEPTED_OUTRIGHT),
    ];
    assert_service_replies(&replies);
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
    assert_service_replies(&replies);
}

#[test]
fn a_null_order_resolves_and_collate_beside_it_is_refused() {
    let catalog =
        SimpleCatalog::new().with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
    #[rustfmt::skip]
    let replies = [
        ("SELECT x FROM t ORDER BY x NULLS FIRST", ACCEPTED_OUTRIGHT),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x NULLS LAST) FROM t", ACCEPTED_OUTRIGHT),
        ("SELECT x FROM t ORDER BY x COLLATE 'und:ci' NULLS LAST", "COLLATE is not supported"),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci' NULLS LAST) FROM t", "COLLATE is not supported"),
        ("SELECT x FROM t ORDER BY x COLLATE 'und:ci', missing", "Unrecognized name: missing"),
        ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci', missing) FROM t", "Unrecognized name: missing"),
    ];
    assert_replies_against(&catalog, &replies, message);
}
