use super::{
    analyzed, assert_bigquery_restrictions, assert_resolves, catalog, rejected_with, resolved,
};
use bigquerysql::DeprecationKind;
use bigquerysql::ErrorKind;
use bigquerysql::analyze;

#[test]
fn analytic_select_passes_resolve_each_subquery_once() {
    super::stack_budget::on_the_parser_stack_budget(|| {
        for (correlated, with_binding, grouped) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, false, true),
            (false, true, true),
        ] {
            let mut query = if correlated {
                "SELECT x + outer_x FROM t".to_owned()
            } else {
                "SELECT x FROM t".to_owned()
            };
            for depth in 0..=8 {
                let sql = if correlated {
                    format!("SELECT ({query}) FROM UNNEST([0]) AS outer_x")
                } else {
                    query.clone()
                };
                assert_eq!(
                    table_resolutions(&sql),
                    1,
                    "depth {depth}, correlated {correlated}, WITH {with_binding}, grouped {grouped}"
                );
                query = if with_binding {
                    format!(
                        "SELECT WITH (a AS 0, ({query}) + a + ROW_NUMBER() OVER ()) FROM UNNEST([0])"
                    )
                } else {
                    format!("SELECT ({query}) + ROW_NUMBER() OVER () FROM UNNEST([0])")
                };
                if grouped {
                    query.push_str(" AS k GROUP BY k");
                }
            }
        }
        for sql in [
            "SELECT SUM((SELECT x FROM t)) OVER () FROM UNNEST([0])",
            "SELECT ROW_NUMBER() OVER (ORDER BY (SELECT x FROM t)) FROM UNNEST([0])",
            "SELECT IF(1 IN (SELECT x FROM t), 1, 0) + ROW_NUMBER() OVER () FROM UNNEST([0])",
            "SELECT STRUCT((SELECT x FROM t) AS x, ROW_NUMBER() OVER () AS rn).* FROM UNNEST([0])",
            "SELECT (SELECT x FROM t) + ROW_NUMBER() OVER () AS rn FROM UNNEST([0]) QUALIFY rn > 0",
            "SELECT (SELECT x FROM t) + SUM(1) + ROW_NUMBER() OVER () FROM UNNEST([0])",
        ] {
            assert_eq!(table_resolutions(sql), 1, "{sql}");
        }
        assert_eq!(
            table_resolutions(
                "SELECT (SELECT x FROM t) + (SELECT x FROM t) + ROW_NUMBER() OVER () \
                 FROM UNNEST([0]) AS k GROUP BY k"
            ),
            2,
        );
        let mut query = "SELECT x FROM t".to_owned();
        for depth in 0..=8 {
            assert_eq!(table_resolutions(&query), 1, "window key depth {depth}");
            query = format!(
                "SELECT ROW_NUMBER() OVER (ORDER BY ({query})) \
                 FROM UNNEST([0]) AS k GROUP BY k"
            );
        }
    });
}

#[test]
fn grouping_makes_select_passes_revisit_a_subquery() {
    let sql = "SELECT (SELECT x + outer_x FROM t) + ROW_NUMBER() OVER () \
               FROM UNNEST([0]) AS outer_x GROUP BY outer_x";
    assert_eq!(table_resolutions(sql), 2, "{sql}");
}

fn table_resolutions(sql: &str) -> usize {
    use super::catalog_stub::{CatalogAnswers, StubCatalog};
    use bigquerysql::{
        Column, SimpleTable, Type,
        catalog::{CatalogError, Table},
    };
    use std::cell::Cell;
    use std::sync::Arc;

    struct CountingCatalog(Cell<usize>);

    impl CatalogAnswers for CountingCatalog {
        fn unanswered(&self, _path: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }

        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            assert_eq!(path, ["t"]);
            self.0.set(self.0.get() + 1);
            Ok(Arc::new(SimpleTable::new(
                "t",
                vec![Column::new("x", Type::Int64)],
            )))
        }
    }

    let catalog = StubCatalog(CountingCatalog(Cell::new(0)));
    let statement = analyze(sql, &catalog).unwrap_or_else(|error| panic!("{sql}: {error}"));
    super::assert_well_formed(sql, statement.statement());
    catalog.0.0.get()
}

#[test]
fn analytic_free_select_items_project_below_the_analytic_scan() {
    assert!(
        !resolved("SELECT ROW_NUMBER() OVER () + 1 AS rn FROM t")
            .contains("AnalyticScan [t.x#1]\n      ProjectScan")
    );
}

#[test]
fn a_materialized_window_column_is_named_after_its_expression() {
    use bigquerysql::resolved::{
        Scan,
        visit::{Node, Visitable},
    };
    for (sql, expected) in [
        (
            "SELECT COUNT(*) OVER (ORDER BY s.a DESC) FROM (SELECT STRUCT(1 AS a) AS s)",
            "a",
        ),
        (
            "SELECT COUNT(*) OVER (ORDER BY x, MOD(x, 2)) FROM t",
            "$orderbycol2",
        ),
    ] {
        let statement = analyzed(sql);
        let ordering = statement
            .descendants()
            .find_map(|node| match node {
                Node::Scan(Scan::Analytic(scan)) => scan.function_group_list[0].order_by.as_ref(),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            ordering
                .order_by_item_list
                .last()
                .unwrap()
                .column_ref
                .column
                .name
                .as_ref(),
            expected
        );
    }
}

#[test]
fn an_aggregate_in_a_window_clause_aggregates_the_query() {
    for sql in [
        "SELECT ROW_NUMBER() OVER (ORDER BY SUM(x)) FROM (SELECT 1 AS x, 2 AS y) GROUP BY y",
        "SELECT ROW_NUMBER() OVER (PARTITION BY COUNT(*)) FROM (SELECT 1 AS x, 2 AS y)",
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("AnalyticScan") && dump.contains("AggregateScan"),
            "for `{sql}`:\n{dump}"
        );
    }
}

#[test]
fn the_window_ordinal_warning_is_the_one_upstream_records() {
    let warnings = |sql: &str| {
        analyze(sql, &catalog())
            .unwrap_or_else(|e| panic!("`{sql}` should resolve: {e}"))
            .deprecation_warnings()
            .to_vec()
    };

    let empty = "select row_number() over ( ORDER BY 2)\nfrom KeyValue\n";
    let raised = warnings(empty);
    let [warning] = raised.as_slice() else {
        panic!("exactly one warning");
    };
    assert_eq!(warning.kind(), DeprecationKind::OrdinalsInOverClause);
    assert_eq!(
        warning.caret_string(empty),
        concat!(
            "Ordinals in the order clause are deprecated at [1:37]\n",
            "select row_number() over ( ORDER BY 2)\n",
            "                                    ^",
        )
    );

    let partitioned = "select row_number() over (PARTITION BY 1 ORDER BY 2)\nfrom KeyValue\n";
    let raised = warnings(partitioned);
    let [warning] = raised.as_slice() else {
        panic!("de-duplicated to exactly one warning");
    };
    assert_eq!(
        warning.caret_string(partitioned),
        concat!(
            "Ordinals in the order clause are deprecated at [1:40]\n",
            "select row_number() over (PARTITION BY 1 ORDER BY 2)\n",
            "                                       ^",
        )
    );

    for sql in [
        "select row_number() over (ORDER BY Key) from KeyValue",
        "select row_number() over (ORDER BY CAST(2 AS INT64)) from KeyValue",
        "select row_number() over (ORDER BY NULL) from KeyValue",
        "select row_number() over (ORDER BY 2.0) from KeyValue",
        "select Key from KeyValue order by 1",
    ] {
        assert!(
            warnings(sql).is_empty(),
            "`{sql}` should warn about nothing"
        );
    }
}

#[test]
fn is_first_does_not_assume_a_value_for_an_unbound_parameter() {
    use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

    for (sql, parameters) in [
        (
            "SELECT IS_FIRST(@n) OVER () FROM UNNEST([1]) AS x",
            QueryParameters::named([("n", Type::Int64)]),
        ),
        (
            "SELECT IS_FIRST(@n) OVER () FROM UNNEST([1]) AS x",
            QueryParameters::named([("n", Type::Int32)]),
        ),
        (
            "SELECT IS_FIRST(CAST(@n AS INT64)) OVER () FROM UNNEST([1]) AS x",
            QueryParameters::named([("n", Type::String)]),
        ),
        (
            "SELECT IS_FIRST(?) OVER () FROM UNNEST([1]) AS x",
            QueryParameters::positional([Type::Int64]),
        ),
    ] {
        let options = AnalyzeOptions::default().with_query_parameters(parameters);
        assert_eq!(
            rejected_with(&catalog(), sql, &options).kind(),
            ErrorKind::Unsupported,
            "for `{sql}`"
        );
    }
}

#[test]
fn analytic_distinct_is_refused_by_function_name() {
    let refused = [
        "BIT_AND(DISTINCT x)",
        "BIT_OR(DISTINCT x)",
        "BIT_XOR(DISTINCT x)",
        "COUNTIF(DISTINCT x > 1)",
        "LOGICAL_AND(DISTINCT x > 1)",
        "LOGICAL_OR(DISTINCT x > 1)",
        "STDDEV_POP(DISTINCT x)",
        "STDDEV_SAMP(DISTINCT x)",
        "VAR_POP(DISTINCT x)",
        "VAR_SAMP(DISTINCT x)",
        "STDDEV(DISTINCT x)",
        "VARIANCE(DISTINCT x)",
    ]
    .map(|call| {
        let name = call[..call.find('(').expect("a call")].to_lowercase();
        let sql = format!("SELECT {call} OVER () AS c FROM UNNEST([1,2,3]) AS x");
        (
            sql,
            format!("Analytic function {name} does not support DISTINCT."),
        )
    });
    assert_bigquery_restrictions(&refused);
    assert_resolves(&refused.map(|(sql, _)| sql.replace("DISTINCT ", "")));
    let mut accepted = Vec::new();
    for call in [
        "ANY_VALUE(DISTINCT x)",
        "AVG(DISTINCT x)",
        "COUNT(DISTINCT x)",
        "MAX(DISTINCT x)",
        "MIN(DISTINCT x)",
        "SUM(DISTINCT x)",
    ] {
        for window in ["OVER ()", "OVER (PARTITION BY x)"] {
            accepted.push(format!(
                "SELECT {call} {window} AS c FROM UNNEST([1,2,3]) AS x"
            ));
        }
    }
    assert_resolves(&accepted);
}
