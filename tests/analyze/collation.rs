use super::udf_stub::StubFunction;
use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_service_replies_with_evidence, catalog, err,
    resolved,
};
use bigquerysql::analyze;
use bigquerysql::{
    AnalysisKind, ArgumentCardinality, Collation, Column, Error, SimpleCatalog, SimpleTable, Type,
    UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature,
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
         smallquery-compliance/tests/upstream_analyze/cases.txt are KNOWN TREE-DIFFERS rather \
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
    assert_service_replies_with_evidence(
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
        "dry runs against bigquerytest-503519, 2026-08-24: the refusal is unpositioned and \
         reads every call of the family, dead code included, and a resolver error anywhere \
         wins over all of them",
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
    assert_service_replies_with_evidence(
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
        "dry runs against bigquerytest-503519, 2026-08-26: the refusal carries no position, so \
         it is a product rule and not a resolver one, and every other comparison operator over \
         the same collated operands is accepted",
    );
}

#[test]
fn a_stored_view_body_is_exempt_from_the_distinct_from_refusal() {
    assert_service_replies_with_evidence(
        &[(
            "CREATE VIEW v AS SELECT COLLATE('a','und:ci') IS DISTINCT FROM \
             COLLATE('A','und:ci') AS c",
            ACCEPTED_OUTRIGHT,
        )],
        "dry run against bigquerytest-503519, 2026-08-26: `CREATE VIEW \
         sq_scratch.v_collate_distinct AS SELECT COLLATE('a','und:ci') IS DISTINCT FROM \
         COLLATE('A','und:ci') AS c` is accepted, where the same comparison written as a query \
         is refused",
    );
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
    assert_service_replies_with_evidence(
        &[(
            "SELECT COLLATE('a','binary') IS DISTINCT FROM COLLATE('A','binary')",
            "Collation 'binary' in collate function is not supported.",
        )],
        "dry run against bigquerytest-503519, 2026-08-26",
    );
}

fn array_scan_columns(sql: &str) -> (Collation, Option<Collation>) {
    use bigquerysql::resolved as r;
    use bigquerysql::resolved::visit::{Node, Visitable};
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
    use bigquerysql::resolved as r;
    use bigquerysql::resolved::visit::{Node, Visitable};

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
    use bigquerysql::resolved as r;
    use bigquerysql::resolved::visit::{Node, Visitable};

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
