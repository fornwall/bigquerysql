use super::{
    ACCEPTED, analyzed, assert_bigquery_restrictions, assert_divergences, assert_outcomes,
    assert_resolves, assert_unsupported, catalog, rejected_with, resolved,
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
fn each_over_clause_rule_names_its_offence() {
    assert_outcomes(&[
        (
            "SELECT ROW_NUMBER() OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing clause is not allowed for analytic function row_number at [1:38]",
        ),
        (
            "SELECT ROW_NUMBER() FROM UNNEST([1]) AS x",
            "Analytic function ROW_NUMBER cannot be called without an OVER clause at [1:8]",
        ),
        (
            "SELECT LENGTH(s) OVER () FROM UNNEST(['a']) AS s",
            "Function LENGTH does not support an OVER clause at [1:8]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN UNBOUNDED FOLLOWING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Starting window framing expression cannot be UNBOUNDED FOLLOWING at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CURRENT ROW AND UNBOUNDED PRECEDING) FROM UNNEST([1]) AS x",
            "Ending window framing expression cannot be UNBOUNDED PRECEDING at [1:61]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS x PRECEDING) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:37]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS '1' PRECEDING) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, but has type STRING at [1:37]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS -1 PRECEDING) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:37]",
        ),
        (
            "SELECT SUM(x) OVER (RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "A RANGE-based window including an OFFSET PRECEDING or OFFSET FOLLOWING window frame boundary requires an ORDER BY at [1:21]",
        ),
        (
            "SELECT SUM(x) OVER (RANGE UNBOUNDED PRECEDING) FROM UNNEST([1]) AS x",
            "A RANGE-based window without ORDER BY includes all rows in the window frame so only RANGE BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING syntax is supported at [1:21]",
        ),
        (
            "SELECT SUM(x) OVER (PARTITION BY x/1) FROM UNNEST([1]) AS x",
            "Partitioning by expressions of type FLOAT64 is not allowed at [1:34]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY [x]) FROM UNNEST([1]) AS x",
            "Ordering by expressions of type ARRAY is not allowed at [1:30]",
        ),
        (
            "SELECT SUM(x) OVER w FROM UNNEST([1]) AS x",
            "Unrecognized window alias w at [1:20]",
        ),
        (
            "SELECT SUM(x) OVER (w PARTITION BY x) FROM UNNEST([1]) AS x WINDOW w AS (PARTITION BY x)",
            "If a window has a PARTITION BY, it cannot reference a named window at [1:21]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(x) OVER () > 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x HAVING SUM(x) OVER () > 1",
            "Analytic function not allowed in HAVING clause at [1:39]",
        ),
        (
            "SELECT ROW_NUMBER() OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT x FROM UNNEST([1]) AS x QUALIFY x = 1",
            "The QUALIFY clause requires analytic function to be present at [1:40]",
        ),
        (
            "SELECT NTILE(x) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be a literal or query parameter at [1:14]",
        ),
        (
            "SELECT NTILE(0) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be at least 1 at [1:14]",
        ),
        (
            "SELECT FIRST_VALUE(NULL) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to FIRST_VALUE must be non-NULL at [1:20]",
        ),
        (
            "SELECT LEAD(x, NULL) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "Argument 2 to LEAD must be non-NULL at [1:16]",
        ),
        (
            "SELECT NTH_VALUE(x, 0) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "Argument 2 to NTH_VALUE must be at least 1 at [1:21]",
        ),
        (
            "SELECT SUM(x) OVER (w ORDER BY x) FROM UNNEST([1]) AS x WINDOW w AS (ORDER BY x)",
            "If a window inherits an ORDER BY from its referenced window, it cannot have an inline ORDER BY at [1:23]",
        ),
    ]);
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
    assert_outcomes(&[
        (
            "SELECT SUM(x) OVER (PARTITION BY SUM(y)) FROM (SELECT 1 AS x, 2 AS y) GROUP BY y",
            "SELECT list expression references column x which is neither grouped nor aggregated at [1:12]",
        ),
        (
            "SELECT SUM(x) OVER (ROWS BETWEEN COUNT(*) PRECEDING AND CURRENT ROW) FROM (SELECT 1 AS x, 2 AS y)",
            "Window framing expression must be a literal or parameter at [1:34]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE ROW_NUMBER() OVER (ORDER BY SUM(x)) = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY SUM(SUM(x))) FROM (SELECT 1 AS x)",
            "Multi-level aggregation requires the enclosing aggregate function to have one \
             or more GROUP BY modifiers. at [1:30]",
        ),
        (
            "SELECT COUNT(*) FROM (SELECT 1 AS x, 2 AS y) GROUP BY y \
             QUALIFY SUM(y) OVER (ROWS BETWEEN x PRECEDING AND CURRENT ROW) = 1",
            "window frame expression references column x which is neither grouped nor \
             aggregated at [1:91]",
        ),
    ]);
}

#[test]
fn a_window_clause_ordinal_is_a_constant_key() {
    assert_resolves(&[
        "SELECT SUM(x) OVER (ORDER BY 1) FROM (SELECT 1 AS x)",
        "SELECT SUM(x) OVER (PARTITION BY 1) FROM (SELECT 1 AS x)",
        "SELECT SUM(x) OVER (PARTITION BY 1 ORDER BY 2) FROM (SELECT 1 AS x)",
        "SELECT SUM(x) OVER (ORDER BY CAST(1 AS INT64)) FROM (SELECT 1 AS x)",
        "SELECT SUM(x) OVER (ORDER BY 0) FROM (SELECT 1 AS x)",
        "SELECT SUM(x) OVER (ORDER BY NULL) FROM (SELECT 1 AS x)",
    ]);
    assert_outcomes(&[
        (
            "SELECT DENSE_RANK(1, 2) OVER (ORDER BY 1) FROM (SELECT 1 AS x)",
            "No matching signature for analytic function DENSE_RANK\n  Argument types: INT64, \
             INT64\n  Signature: DENSE_RANK()\n    Signature accepts at most 0 arguments, found 2 \
             arguments at [1:8]",
        ),
        (
            "SELECT ROW_NUMBER(1) OVER (ORDER BY 1) FROM (SELECT 1 AS x)",
            "No matching signature for analytic function ROW_NUMBER\n  Argument types: INT64\n  \
             Signature: ROW_NUMBER()\n    Signature accepts at most 0 arguments, found 1 argument \
             at [1:8]",
        ),
    ]);
    assert_outcomes(&[(
        "SELECT RANK(1) OVER (ORDER BY 1) FROM (SELECT 1 AS x)",
        "No matching signature for analytic function RANK\n  Argument types: INT64\n  \
         Signature: RANK()\n    Signature accepts at most 0 arguments, found 1 argument at [1:8]",
    )]);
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
fn a_frame_boundary_is_the_value_its_cast_chain_folds_to() {
    assert_resolves(&[
        "SELECT MIN(x) OVER (ORDER BY CAST(x AS FLOAT64) \
         RANGE BETWEEN CAST('inf' AS FLOAT64) PRECEDING AND CURRENT ROW) \
         FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(NUMERIC '1' AS INT64) PRECEDING \
         AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(CAST(1.0 AS STRING) AS INT64) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(CAST(1.5 AS NUMERIC) AS INT64) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN SAFE_CAST(NUMERIC '1' AS INT64) PRECEDING \
         AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('2' AS INT64) PRECEDING \
         AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CAST(1.5 AS NUMERIC) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS BIGNUMERIC) RANGE BETWEEN \
         CAST(1.5 AS BIGNUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
         CAST(-0.00000000049 AS NUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CAST(+1.5 AS NUMERIC) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS FLOAT64) RANGE BETWEEN CAST(1.5 AS NUMERIC) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CURRENT ROW \
         AND CAST(1.5 AS NUMERIC) FOLLOWING) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER w FROM UNNEST([1]) AS x \
         WINDOW w AS (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CAST(1.5 AS NUMERIC) PRECEDING \
         AND CURRENT ROW)",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS FLOAT64) RANGE BETWEEN \
         CAST('0x10' AS FLOAT64) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS FLOAT64) RANGE BETWEEN \
         SAFE_CAST('0x10' AS FLOAT64) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
         CAST(CAST(1.5 AS FLOAT64) AS NUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
        "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN \
         CAST(CAST(CAST(1.5 AS FLOAT64) AS NUMERIC) AS INT64) \
         PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
    ]);

    assert_outcomes(&[
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(NUMERIC '-1' AS INT64) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CAST(-1.5 AS NUMERIC) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS BIGNUMERIC) RANGE BETWEEN \
             CAST(-1.5 AS BIGNUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:66]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CURRENT ROW \
             AND CAST(-1.5 AS NUMERIC) FOLLOWING) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:79]",
        ),
        (
            "SELECT SUM(x) OVER w FROM UNNEST([1]) AS x \
             WINDOW w AS (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN CAST(-1.5 AS NUMERIC) \
             PRECEDING AND CURRENT ROW)",
            "Window framing expression cannot evaluate to a negative value at [1:99]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(CAST(-1.0 AS STRING) AS INT64) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
             CAST(-0.0000000005 AS NUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
             CAST(+(-1.5) AS NUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS FLOAT64) RANGE BETWEEN \
             CAST('-0x10' AS FLOAT64) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
             CAST(CAST(-1.5 AS FLOAT64) AS NUMERIC) PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression cannot evaluate to a negative value at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN x PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(x AS INT64) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT MIN(x) OVER (ORDER BY CAST(x AS FLOAT64) \
             RANGE BETWEEN CAST('abc' AS FLOAT64) PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(CAST(1e15 AS STRING) AS INT64) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN \
             CAST(NUMERIC '9223372036854775807.5' AS INT64) PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
             CAST(1e29 AS NUMERIC) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('abc' AS TIMESTAMP) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('10' AS INTERVAL) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression must be a literal or parameter at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS FLOAT64) RANGE BETWEEN \
             SAFE_CAST('0x' AS FLOAT64) PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression cannot be NULL at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY CAST(x AS NUMERIC) RANGE BETWEEN \
             SAFE_CAST(CAST(1e30 AS FLOAT64) AS NUMERIC) PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression cannot be NULL at [1:63]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(1.5 AS STRING) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type STRING at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('2020-01-01' AS TIMESTAMP) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type TIMESTAMP at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('2020-01-01 12:34:56' AS DATETIME) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type DATETIME at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('12:34:56' AS TIME) \
             PRECEDING AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type TIME at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN \
             CAST(DATETIME '2020-01-01 12:34:56' AS DATE) PRECEDING AND CURRENT ROW) \
             FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type DATE at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST('1-2' AS INTERVAL) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type INTERVAL at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(1.5 AS NUMERIC) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type NUMERIC at [1:45]",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ROWS BETWEEN CAST(2.0 AS BIGNUMERIC) PRECEDING \
             AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "Window framing expression for ROWS can only be of integer type, \
             but has type BIGNUMERIC at [1:45]",
        ),
    ]);
}

#[test]
fn a_non_aggregate_argument_is_a_literal_through_its_casts() {
    assert_resolves(&[
        "SELECT NTILE(CAST('abc' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT LEAD(x, CAST('abc' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST('2' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(NUMERIC '2' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(NUMERIC '2.5' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(NUMERIC '99999999999999999999999999999' AS INT64)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(CAST(2.0 AS STRING) AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(CAST(1e15 AS STRING) AS INT64)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(CAST(2.0 AS NUMERIC) AS INT64)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT NTILE(CAST(CAST(DATE '2020-01-01' AS STRING) AS INT64)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT PERCENTILE_CONT(x, CAST('0.5' AS FLOAT64)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_DISC(x, CAST('0.5' AS FLOAT64)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST('0.5' AS NUMERIC)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST(0.5 AS NUMERIC)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST(0.5 AS BIGNUMERIC)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST(+0.5 AS NUMERIC)) OVER () FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST(CAST(0.5 AS FLOAT64) AS NUMERIC)) OVER () \
         FROM (SELECT 1 AS x)",
        "SELECT PERCENTILE_CONT(x, CAST(1e29 AS NUMERIC)) OVER () FROM (SELECT 1 AS x)",
        "SELECT FIRST_VALUE(CAST(DATE '2020-01-01' AS STRING)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS STRING)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(CAST('0.5' AS FLOAT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT LAST_VALUE(CAST(CAST(1.5 AS FLOAT64) AS NUMERIC)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT LAST_VALUE(CAST(1.5 AS NUMERIC)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(CAST(NUMERIC '1.5' AS STRING)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST('0.5' AS FLOAT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST('0.5' AS NUMERIC)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(NUMERIC '1' AS INT64)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(DATE '2020-01-01' AS TIMESTAMP)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(TIMESTAMP '2020-01-01 00:00:00+00' AS DATE)) \
         OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(DATETIME '2006-01-02 03:04:05.123456' AS TIME)) \
         OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(INTERVAL '1-2' YEAR TO MONTH AS STRING)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(SAFE_CAST(CAST('1-2' AS INTERVAL) AS STRING)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
        "SELECT STRING_AGG(x, CAST(INTERVAL '1' DAY AS STRING)) FROM UNNEST(['a']) AS x",
        "SELECT FIRST_VALUE(CAST('abc' AS INTERVAL)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
        "SELECT FIRST_VALUE(CAST('2020-01-01 00:00:00+05:30' AS TIMESTAMP)) OVER (ORDER BY x) \
         FROM UNNEST([1]) AS x",
    ]);

    assert_outcomes(&[
        (
            "SELECT PERCENTILE_CONT(x, CAST(2 AS FLOAT64)) OVER () FROM (SELECT 1 AS x)",
            "Argument 2 to PERCENTILE_CONT must be between 0 and 1 at [1:27]",
        ),
        (
            "SELECT PERCENTILE_CONT(x, CAST(2.0 AS NUMERIC)) OVER () FROM (SELECT 1 AS x)",
            "Argument 2 to PERCENTILE_CONT must be between 0 and 1 at [1:27]",
        ),
        (
            "SELECT NTILE(CAST(0 AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be at least 1 at [1:14]",
        ),
        (
            "SELECT NTILE(CAST(NUMERIC '0' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be at least 1 at [1:14]",
        ),
        (
            "SELECT NTILE(CAST(NUMERIC '0.4' AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be at least 1 at [1:14]",
        ),
        (
            "SELECT NTILE(CAST(x AS INT64)) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "The argument to NTILE must be a literal or query parameter at [1:14]",
        ),
    ]);

    // a SAFE_CAST folds to NULL only when it fails; a failing CAST is left to evaluation
    const NULL_ARGUMENT: &str = "The argument to FIRST_VALUE must be non-NULL at [1:20]";
    let first_value = |argument: &str| {
        format!("SELECT FIRST_VALUE({argument}) OVER (ORDER BY x) FROM UNNEST([1]) AS x")
    };
    assert_outcomes(&[
        (
            first_value("SAFE_CAST('2020-01-01 00:00:00+00' AS TIMESTAMP)"),
            ACCEPTED,
        ),
        (
            first_value("SAFE_CAST('2020-01-01 12:34:56' AS DATETIME)"),
            ACCEPTED,
        ),
        (first_value("SAFE_CAST('12:34:56' AS TIME)"), ACCEPTED),
        (first_value("SAFE_CAST('abc' AS TIMESTAMP)"), NULL_ARGUMENT),
        (first_value("SAFE_CAST('abc' AS DATETIME)"), NULL_ARGUMENT),
        (first_value("SAFE_CAST('abc' AS TIME)"), NULL_ARGUMENT),
        (first_value("CAST('abc' AS TIMESTAMP)"), ACCEPTED),
        (first_value("CAST('abc' AS DATETIME)"), ACCEPTED),
        (first_value("CAST('abc' AS TIME)"), ACCEPTED),
        (first_value("SAFE_CAST('1-2' AS INTERVAL)"), ACCEPTED),
        (
            first_value("SAFE_CAST('1-2 3 4:5:6.789' AS INTERVAL)"),
            ACCEPTED,
        ),
        (first_value("SAFE_CAST('P1Y' AS INTERVAL)"), ACCEPTED),
        (
            first_value("SAFE_CAST('0:0:0.000000001' AS INTERVAL)"),
            ACCEPTED,
        ),
        (first_value("SAFE_CAST('10000-0' AS INTERVAL)"), ACCEPTED),
        (first_value("SAFE_CAST('abc' AS INTERVAL)"), NULL_ARGUMENT),
        (first_value("SAFE_CAST('10' AS INTERVAL)"), NULL_ARGUMENT),
        (first_value("SAFE_CAST('1 2' AS INTERVAL)"), NULL_ARGUMENT),
        (
            first_value("SAFE_CAST('  1-2  ' AS INTERVAL)"),
            NULL_ARGUMENT,
        ),
        (
            first_value("SAFE_CAST('99999999999999999999-0' AS INTERVAL)"),
            NULL_ARGUMENT,
        ),
        (
            first_value("SAFE_CAST('10001-0' AS INTERVAL)"),
            NULL_ARGUMENT,
        ),
        (
            first_value("SAFE_CAST('0:0:0.0000000001' AS INTERVAL)"),
            NULL_ARGUMENT,
        ),
        (first_value("SAFE_CAST('PT1.S' AS INTERVAL)"), NULL_ARGUMENT),
        (
            first_value("SAFE_CAST('P1Y2M<3D' AS INTERVAL)"),
            NULL_ARGUMENT,
        ),
    ]);

    assert_unsupported(&[
        "SELECT FIRST_VALUE(CAST('2020-01-01 00:00:00 America/New_York' AS TIMESTAMP)) \
         OVER (ORDER BY x) FROM UNNEST([1]) AS x",
    ]);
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
fn is_first_and_is_last_take_a_literal_and_no_frame() {
    #[rustfmt::skip]
    assert_outcomes(
        &[
            (
                "SELECT x, IS_FIRST(2) OVER (ORDER BY x) AS f FROM UNNEST([1,2,3]) AS x",
                ACCEPTED,
            ),
            ("SELECT IS_FIRST(2) OVER () FROM UNNEST([1,2,3]) AS x", ACCEPTED),
            (
                "SELECT IS_FIRST(2) OVER (PARTITION BY x) FROM UNNEST([1,2,3]) AS x",
                ACCEPTED,
            ),
            (
                "SELECT IS_FIRST(NULL) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "The argument to the function is_first() cannot be null or negative",
            ),
            ("SELECT IS_FIRST(0) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x", ACCEPTED),
            (
                "SELECT IS_FIRST(-1) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "The argument to the function is_first() cannot be null or negative",
            ),
            (
                "SELECT IS_FIRST(CAST(2 AS INT64)) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                ACCEPTED,
            ),
            (
                "SELECT IS_FIRST(2) OVER w FROM UNNEST([1,2,3]) AS x WINDOW w AS (ORDER BY x)",
                ACCEPTED,
            ),
            ("SELECT IS_LAST(2) OVER () FROM UNNEST([1,2,3]) AS x", ACCEPTED),
            (
                "SELECT IS_FIRST(2) FROM UNNEST([1,2,3]) AS x",
                "Analytic function IS_FIRST cannot be called without an OVER clause \
                 at [1:8]",
            ),
            (
                "SELECT IS_LAST(2) FROM UNNEST([1,2,3]) AS x",
                "Analytic function IS_LAST cannot be called without an OVER clause \
                 at [1:8]",
            ),
            (
                "SELECT IS_FIRST() OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "No matching signature for analytic function IS_FIRST with no arguments\n  \
                 Signature: IS_FIRST(INT64)\n    Signature requires at least 1 argument, found 0 \
                 arguments at [1:8]",
            ),
            (
                "SELECT IS_FIRST(2, 3) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "No matching signature for analytic function IS_FIRST\n  Argument types: \
                 INT64, INT64\n  Signature: IS_FIRST(INT64)\n    Signature accepts at most 1 \
                 argument, found 2 arguments at [1:8]",
            ),
            (
                "SELECT IS_FIRST('a') OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "No matching signature for analytic function IS_FIRST\n  Argument types: \
                 STRING\n  Signature: IS_FIRST(INT64)\n    Argument 1: Unable to coerce type \
                 STRING to expected type INT64 at [1:8]",
            ),
            (
                "SELECT IS_FIRST(2.5) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "No matching signature for analytic function IS_FIRST\n  Argument types: \
                 FLOAT64\n  Signature: IS_FIRST(INT64)\n    Argument 1: Unable to coerce type \
                 FLOAT64 to expected type INT64 at [1:8]",
            ),
            (
                "SELECT IS_FIRST(x) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "The argument to IS_FIRST must be a literal or query parameter at [1:17]",
            ),
            (
                "SELECT IS_FIRST(1+1) OVER () FROM UNNEST([1,2]) AS x",
                "The argument to IS_FIRST must be a literal or query parameter at [1:17]",
            ),
            (
                "SELECT IS_FIRST((SELECT 1)) OVER () FROM UNNEST([1,2]) AS x",
                "The argument to IS_FIRST must be a literal or query parameter at [1:17]",
            ),
            (
                "SELECT IS_FIRST(2) OVER (ORDER BY x ROWS BETWEEN UNBOUNDED PRECEDING AND \
                 CURRENT ROW) FROM UNNEST([1,2,3]) AS x",
                "Window framing clause is not allowed for analytic function is_first \
                 at [1:37]",
            ),
            (
                "SELECT IS_LAST(2) OVER (ORDER BY x ROWS BETWEEN UNBOUNDED PRECEDING AND \
                 CURRENT ROW) FROM UNNEST([1,2]) AS x",
                "Window framing clause is not allowed for analytic function is_last \
                 at [1:36]",
            ),
            (
                "SELECT IS_FIRST(2) OVER w FROM UNNEST([1,2]) AS x \
                 WINDOW w AS (ORDER BY x ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING)",
                "Window framing clause is not allowed for analytic function is_first \
                 at [1:75]",
            ),
            (
                "SELECT IS_FIRST(2 RESPECT NULLS) OVER () FROM UNNEST([1,2]) AS x",
                "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function \
                 IS_FIRST at [1:8]",
            ),
            (
                "SELECT IS_FIRST(DISTINCT 2) OVER () FROM UNNEST([1,2]) AS x",
                "DISTINCT is not allowed for analytic function is_first at [1:8]",
            ),
            (
                "SELECT SAFE.IS_FIRST(2) OVER (ORDER BY x) FROM UNNEST([1,2,3]) AS x",
                "SAFE is unsupported with analytic function is_first",
            ),
            (
                "SELECT SAFE.IS_LAST(2) OVER () FROM UNNEST([1,2]) AS x",
                "SAFE is unsupported with analytic function is_last",
            ),
            (
                "SELECT COUNT(*) FROM UNNEST([1,2,3]) AS x WHERE IS_FIRST(2) OVER (ORDER BY x)",
                "Analytic function not allowed in WHERE clause at [1:49]",
            ),
        ],
    );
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
    assert_outcomes(&[
        (
            "SELECT LEAD(DISTINCT x) OVER (ORDER BY x) AS c FROM UNNEST([1,2,3]) AS x",
            "DISTINCT is not allowed for analytic function lead at [1:8]",
        ),
        (
            "SELECT CORR(DISTINCT x, x) OVER () AS c FROM UNNEST([1.0,2.0]) AS x",
            "DISTINCT is not allowed for function CORR at [1:8]",
        ),
    ]);
}

const PERCENTILE_CONT_STRING: &str = "No matching signature for aggregate function \
     PERCENTILE_CONT\n  Argument types: STRING, INT64\n  Signature: PERCENTILE_CONT(FLOAT64, \
     FLOAT64)\n    Argument 1: Unable to coerce type STRING to expected type FLOAT64\n  \
     Signature: PERCENTILE_CONT(NUMERIC, NUMERIC)\n    Argument 1: Unable to coerce type STRING \
     to expected type NUMERIC\n  Signature: PERCENTILE_CONT(BIGNUMERIC, BIGNUMERIC)\n    \
     Argument 1: Unable to coerce type STRING to expected type BIGNUMERIC at [1:8]";

const RANGE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in RANGE clauses of analytic functions.";

const RANGE_NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in RANGE clauses of analytic functions.";

const AGGREGATE_NULLS_LAST: &str =
    "NULLS LAST not supported with ascending sort order in aggregate functions.";

const AGGREGATE_NULLS_FIRST: &str =
    "NULLS FIRST not supported with descending sort order in aggregate functions.";

#[test]
fn qualify_reports_an_ungrouped_column_before_a_missing_analytic() {
    assert_outcomes(&[
        (
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) t GROUP BY x QUALIFY t.y > 0",
            "QUALIFY clause expression references t.y which is neither grouped nor \
                   aggregated at [1:60]",
        ),
        (
            "SELECT y FROM (SELECT 1 AS x, 2 AS y) GROUP BY y \
                  QUALIFY SUM(y) OVER \
                  (ROWS BETWEEN x PRECEDING AND CURRENT ROW) = 1",
            "window frame expression references column x which is neither grouped nor \
                   aggregated at [1:84]",
        ),
        (
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) GROUP BY x QUALIFY COUNT(*) > 1",
            "The QUALIFY clause requires analytic function to be present at [1:58]",
        ),
        (
            "SELECT x FROM (SELECT 1 AS x, 2 AS y) QUALIFY COUNT(*) > 1",
            "SELECT list expression references column x which is neither grouped nor \
                   aggregated at [1:8]",
        ),
    ]);
}

#[test]
fn a_misplaced_analytic_is_reported_before_its_arguments_resolve() {
    assert_outcomes(&[
        (
            "SELECT nosuchfn() OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT SQRT(123) OVER ()",
            "Analytic function not allowed in SELECT without FROM clause at [1:8]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE nosuchfn() OVER () = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE ROW_NUMBER() OVER (ORDER BY nosuch) = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE ROW_NUMBER() OVER (ORDER BY [x]) = 1",
            "Analytic function not allowed in WHERE clause at [1:38]",
        ),
    ]);
}

#[test]
fn an_analytic_inside_an_aggregate_is_reported_by_clause_first() {
    assert_outcomes(&[
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(nosuchfn() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE COUNT(DISTINCT ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in WHERE clause at [1:53]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x WHERE SUM(SUM(ROW_NUMBER() OVER ())) = 1",
            "Analytic function not allowed in WHERE clause at [1:46]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x GROUP BY SUM(COUNT(x) OVER ())",
            "Analytic function not allowed in GROUP BY at [1:45]",
        ),
        (
            "SELECT COUNT(*) FROM UNNEST([1]) AS x HAVING SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic function not allowed in HAVING clause at [1:50]",
        ),
        (
            "SELECT SUM(ROW_NUMBER() OVER ())",
            "Analytic function not allowed in SELECT without FROM clause at [1:12]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x LIMIT SUM(ROW_NUMBER() OVER ())",
            "Analytic function not allowed in LIMIT OFFSET at [1:42]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x JOIN UNNEST([2]) AS y \
                  ON SUM(ROW_NUMBER() OVER ()) = y",
            "Analytic function not allowed in ON clause at [1:61]",
        ),
        (
            "SELECT 1 FROM UNNEST([SUM(ROW_NUMBER() OVER ())])",
            "Analytic function not allowed in UNNEST at [1:27]",
        ),
        (
            "SELECT ROW_NUMBER() OVER (ORDER BY SUM(ROW_NUMBER() OVER ())) \
                  FROM UNNEST([1]) AS x",
            "Analytic function not allowed in Window ORDER BY at [1:40]",
        ),
        (
            "SELECT ROW_NUMBER() OVER (PARTITION BY SUM(ROW_NUMBER() OVER ())) \
                  FROM UNNEST([1]) AS x",
            "Analytic function not allowed in PARTITION BY at [1:44]",
        ),
        (
            "CREATE TABLE sq_scratch.anz_probe_zz (p INT64, x INT64) \
                  CLUSTER BY SUM(RANK() OVER ())",
            "Analytic function not allowed in CLUSTER BY at [1:72]",
        ),
        (
            "CREATE TABLE sq_scratch.anz_probe_zz (p INT64, x INT64) \
                  PARTITION BY SUM(RANK() OVER ())",
            "Analytic function not allowed in PARTITION BY at [1:74]",
        ),
        (
            "SELECT SUM(ROW_NUMBER() OVER ()) FROM UNNEST([1]) AS x",
            "Analytic functions cannot be arguments to aggregate functions at [1:8]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x QUALIFY SUM(ROW_NUMBER() OVER ()) = 1",
            "Analytic functions cannot be arguments to aggregate functions at [1:40]",
        ),
        (
            "SELECT 1 FROM UNNEST([1]) AS x ORDER BY SUM(ROW_NUMBER() OVER ())",
            "Analytic functions cannot be arguments to aggregate functions at [1:41]",
        ),
        (
            "SELECT SUM(RANK() OVER ()) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:24]",
        ),
        (
            "SELECT SUM(nosuchfn() OVER ()) FROM UNNEST([1]) AS x",
            "Function not found: nosuchfn at [1:12]",
        ),
    ]);
}

#[test]
fn an_analytic_signature_mismatch_is_reported_before_window_rules() {
    assert_outcomes(&[
        (
            "SELECT RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function RANK\n  \
                   Argument types: INT64\n  Signature: RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT PERCENTILE_CONT(DISTINCT x, 0) OVER () FROM UNNEST(['a']) AS x",
            PERCENTILE_CONT_STRING,
        ),
        (
            "SELECT FIRST_VALUE() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function FIRST_VALUE with no arguments\n  \
                   Signature: FIRST_VALUE(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT LAST_VALUE() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LAST_VALUE with no arguments\n  \
                   Signature: LAST_VALUE(T1)\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT LAG() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LAG with no arguments\n  \
                   Signature: LAG(T1, [INT64], [T1])\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT LEAD() OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function LEAD with no arguments\n  \
                   Signature: LEAD(T1, [INT64], [T1])\n    \
                   Signature requires at least 1 argument, found 0 arguments at [1:8]",
        ),
        (
            "SELECT NTH_VALUE(x) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function NTH_VALUE\n  \
                   Argument types: INT64\n  Signature: NTH_VALUE(T1, INT64)\n    \
                   Signature requires at least 2 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT NTILE('a') OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function NTILE\n  \
                   Argument types: STRING\n  Signature: NTILE(INT64)\n    \
                   Argument 1: Unable to coerce type STRING to expected type INT64 at [1:8]",
        ),
        (
            "SELECT DENSE_RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function DENSE_RANK\n  \
                   Argument types: INT64\n  Signature: DENSE_RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT PERCENT_RANK(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function PERCENT_RANK\n  \
                   Argument types: INT64\n  Signature: PERCENT_RANK()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT CUME_DIST(1) OVER () FROM UNNEST([1]) AS x",
            "No matching signature for analytic function CUME_DIST\n  \
                   Argument types: INT64\n  Signature: CUME_DIST()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT ROW_NUMBER(1) OVER (ORDER BY x ROWS BETWEEN UNBOUNDED PRECEDING \
                  AND CURRENT ROW) FROM UNNEST([1]) AS x",
            "No matching signature for analytic function ROW_NUMBER\n  \
                   Argument types: INT64\n  Signature: ROW_NUMBER()\n    \
                   Signature accepts at most 0 arguments, found 1 argument at [1:8]",
        ),
        (
            "SELECT PERCENTILE_DISC(x) OVER (ORDER BY x) FROM UNNEST([1.0]) AS x",
            "No matching signature for aggregate function PERCENTILE_DISC\n  \
                   Argument types: FLOAT64\n  Signature: PERCENTILE_DISC(T1, FLOAT64)\n    \
                   Signature requires at least 2 arguments, found 1 argument\n  \
                   Signature: PERCENTILE_DISC(T1, NUMERIC)\n    \
                   Signature requires at least 2 arguments, found 1 argument\n  \
                   Signature: PERCENTILE_DISC(T1, BIGNUMERIC)\n    \
                   Signature requires at least 2 arguments, found 1 argument at [1:8]",
        ),
    ]);
}

#[test]
fn window_rules_apply_once_the_signature_matches() {
    assert_outcomes(&[
        (
            "SELECT RANK() OVER () FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        (
            "SELECT RANK() OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) \
                  FROM UNNEST([1]) AS x",
            "Window framing clause is not allowed for analytic function rank at [1:32]",
        ),
        (
            "SELECT PERCENTILE_CONT(DISTINCT x, 0) OVER (ORDER BY x) \
                  FROM UNNEST([1.0]) AS x",
            "Window ORDER BY is not allowed for analytic function percentile_cont \
                   at [1:45]",
        ),
        (
            "SELECT RANK() OVER (PARTITION BY nosuchcol) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        (
            "SELECT RANK() OVER (PARTITION BY CAST(NULL AS JSON)) FROM UNNEST([1]) AS x",
            "Window ORDER BY is required for analytic function rank at [1:20]",
        ),
        (
            "SELECT SUM(DISTINCT x) OVER (ORDER BY x) FROM UNNEST([1]) AS x",
            "Window ORDER BY is not allowed if DISTINCT is specified at [1:30]",
        ),
        (
            "SELECT PERCENTILE_DISC(DISTINCT 'a', 0) OVER (ORDER BY x) \
                  FROM UNNEST([1.0]) AS x",
            "Window ORDER BY is not allowed for analytic function percentile_disc \
                   at [1:47]",
        ),
    ]);
}

#[test]
fn an_aggregate_null_order_is_reported_before_a_window_null_order() {
    const ONLY_UNION_ALL: &str = "Only UNION ALL is supported for WITH RECURSIVE.";
    assert_outcomes(&[
        (
            "SELECT COUNT(*) AS a, SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "SELECT ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "SELECT LAG(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "SELECT ARRAY_AGG(x ORDER BY x ASC NULLS LAST) AS a, SUM(COUNT(*)) OVER (ORDER BY \
             COUNT(*) ASC NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            AGGREGATE_NULLS_LAST,
        ),
        (
            "SELECT SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC NULLS LAST) AS b, ARRAY_AGG(x \
             ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            AGGREGATE_NULLS_LAST,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION DISTINCT SELECT n + 1 FROM t WHERE n < 3) \
             SELECT SUM(n) OVER (ORDER BY n ASC NULLS LAST) FROM t",
            ONLY_UNION_ALL,
        ),
    ]);
}

#[test]
fn a_window_null_order_is_reported_after_earlier_rules() {
    assert_outcomes(&[
        (
            "SELECT SAFE.SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            "SAFE is unsupported with analytic function sum",
        ),
        (
            "SELECT ARRAY_AGG(x HAVING MAX x) AS h, SUM(COUNT(*)) OVER (ORDER BY COUNT(*) ASC \
             NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x GROUP BY x",
            "Unsupported having modifier in the aggregate function array_agg.",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, \
             ARRAY_IS_DISTINCT([STRUCT(1 AS b)]) AS d FROM UNNEST([3, NULL, 1]) x",
            "Type ARRAY<STRUCT<b INT64>> is not supported by ARRAY_IS_DISTINCT function.",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, COLLATE('a', 'binary') AS c \
             FROM UNNEST([3, NULL, 1]) x",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT SUM(x) OVER (PARTITION BY s ORDER BY x ASC NULLS LAST) AS a \
             FROM (SELECT 1 AS x, STRUCT(1 AS a) AS s)",
            "Partitioning by expressions of type STRUCT is unsupported",
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, ([1] IS DISTINCT FROM [2]) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            "IS DISTINCT FROM can't be used with arguments of type ARRAY",
        ),
        (
            "SELECT SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person \
             TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person \
             TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas AS SELECT AS VALUE \
             STRUCT(SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a) FROM UNNEST([3, NULL, 1]) x",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas OPTIONS(use_longest_match = true) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas OPTIONS(require_partition_filter = true) AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY UPPER(CAST(a AS STRING)) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas PARTITION BY UPPER(CAST(a AS STRING)) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "PARTITION BY expression must be DATE(<timestamp_column>), DATE(<datetime_column>), \
             DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
             TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
             DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
             GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b ARRAY<INT64> NOT NULL) AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, [1] AS b FROM UNNEST([3, NULL, 1]) x",
            "NOT NULL cannot be applied to ARRAY field 'b'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, `bad!name` STRING) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS `bad!name` FROM UNNEST([3, NULL, 1]) x",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, s STRING COLLATE 'binary') AS SELECT \
             SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS s FROM UNNEST([3, NULL, 1]) x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b STRUCT<c INT64>) CLUSTER BY b AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, STRUCT(1 AS c) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            "CLUSTER BY columns may only have simple types, but column b has type STRUCT<c INT64>",
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, PRIMARY KEY (a)) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 (k, a) AS SELECT id AS k, SUM(id) OVER \
             (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            "Explicit column lists not supported for MATERIALIZED VIEW",
        ),
        (
            "@{made_up_hint=5} CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 AS SELECT id AS k, \
             SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            "Hints (@{...}) are unsupported.",
        ),
    ]);
}

#[test]
fn a_window_null_order_is_reported_before_later_rules() {
    assert_outcomes(&[
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS `bad!name` \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT AS VALUE SUM(x) OVER (ORDER BY x ASC NULLS LAST) FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT AS VALUE STRUCT(SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS `bad!name`) \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, _partition_zz STRING) AS SELECT SUM(x) \
             OVER (ORDER BY x ASC NULLS LAST) AS a, 'z' AS _partition_zz \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY a, a AS SELECT SUM(x) OVER (ORDER BY \
             x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY a, b, c, d, e AS SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS a, 1 AS b, 2 AS c, 3 AS d, 4 AS e \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas CLUSTER BY b AS SELECT SUM(x) OVER (ORDER BY x \
             ASC NULLS LAST) AS a, CAST('z' AS BYTES) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, PRIMARY KEY () NOT ENFORCED) AS \
             SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT @{made_up_hint=5} SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 CLUSTER BY k, k AS SELECT id AS k, \
             SUM(id) OVER (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            RANGE_NULLS_LAST,
        ),
    ]);
}

#[test]
fn a_window_null_order_is_refused_by_statement_kind() {
    assert_outcomes(&[
        (
            "CREATE OR REPLACE VIEW sq_scratch.anz_v AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "CREATE OR REPLACE TABLE FUNCTION sq_scratch.zz_anz_tf() AS SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.anz_mv5 AS SELECT id AS k, SUM(id) OVER \
             (ORDER BY id ASC NULLS LAST) AS a FROM sq_scratch.gt_person",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TABLE sq_scratch.zz_anz_ctas AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "ASSERT (SELECT COUNT(*) FROM (SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x)) > 0",
            RANGE_NULLS_LAST,
        ),
        (
            "CREATE TEMP TABLE zz_anz_tt AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a \
             FROM UNNEST([3, NULL, 1]) x",
            "Use of CREATE TEMPORARY TABLE requires a script or session",
        ),
    ]);
    // BigQuery checks the referenced table's primary key, which this catalog cannot answer,
    // before this rule.
    assert_divergences(&[(
        "CREATE TABLE sq_scratch.zz_anz_ctas (a INT64, b INT64, FOREIGN KEY (b) REFERENCES \
             sq_scratch.gt_person(id) NOT ENFORCED) AS SELECT SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) AS a, 1 AS b FROM UNNEST([3, NULL, 1]) x",
        ACCEPTED,
        "Table sq_scratch.gt_person does not have Primary Key constraints",
    )]);
}

#[test]
fn a_window_null_order_is_checked_per_call() {
    assert_outcomes(&[
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, SUM(x) OVER (ORDER BY x DESC \
             NULLS FIRST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x DESC NULLS FIRST) AS a, SUM(x) OVER (ORDER BY x ASC \
             NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) AS a, SUM(x) OVER (ORDER BY x \
             ASC NULLS LAST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) AS a, ROW_NUMBER() OVER (ORDER BY x ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            ACCEPTED,
        ),
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED PRECEDING AND \
             CURRENT ROW) AS a, AVG(x) OVER (ORDER BY x ASC NULLS LAST) AS b \
             FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (PARTITION BY x ORDER BY x ASC NULLS LAST ROWS BETWEEN UNBOUNDED \
             PRECEDING AND CURRENT ROW) AS a, SUM(x) OVER (PARTITION BY x ORDER BY x DESC NULLS \
             FIRST) AS b FROM UNNEST([3, NULL, 1]) x",
            RANGE_NULLS_FIRST,
        ),
        (
            "SELECT SUM(x) OVER w FROM UNNEST([3, NULL, 1]) x WINDOW w AS (ORDER BY x ASC NULLS \
             LAST)",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT SUM(x) OVER (w ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) \
             FROM UNNEST([3, NULL, 1]) x WINDOW w AS (ORDER BY x ASC NULLS LAST)",
            ACCEPTED,
        ),
        (
            "SELECT x FROM UNNEST([3, NULL, 1]) x QUALIFY SUM(x) OVER (ORDER BY x ASC NULLS \
             LAST) > 0",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT 1 AS n |> EXTEND SUM(n) OVER (ORDER BY n ASC NULLS LAST) AS a",
            RANGE_NULLS_LAST,
        ),
    ]);
}

#[test]
fn a_window_null_order_is_checked_across_query_blocks() {
    assert_outcomes(&[
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a FROM (SELECT [STRUCT(1 AS b)] AS \
             c UNION DISTINCT SELECT [STRUCT(2 AS b)]) CROSS JOIN UNNEST([3, NULL, 1]) x",
            "Type ARRAY is not supported in UNION DISTINCT operation",
        ),
        (
            "SELECT (SELECT SUM(y) OVER (ORDER BY y ASC NULLS LAST) FROM UNNEST([1]) y LIMIT 1) \
             AS a, ARRAY_AGG(z ORDER BY z DESC NULLS FIRST) AS b FROM UNNEST([1]) z",
            AGGREGATE_NULLS_FIRST,
        ),
        (
            "SELECT SUM(y) OVER (ORDER BY y ASC NULLS LAST) AS a FROM (SELECT ARRAY_AGG(x ORDER \
             BY x DESC NULLS FIRST)[OFFSET(0)] AS y FROM UNNEST([3, NULL, 1]) x)",
            AGGREGATE_NULLS_FIRST,
        ),
        // the innermost query block's violation answers, a set-operation arm's included
        (
            "SELECT SUM(x) OVER (ORDER BY x ASC NULLS LAST) AS a, [STRUCT(1 AS b)] AS c \
             FROM UNNEST([3, NULL, 1]) x UNION DISTINCT SELECT 1, [STRUCT(2 AS b)]",
            RANGE_NULLS_LAST,
        ),
        (
            "SELECT ARRAY_AGG(z ORDER BY z DESC NULLS FIRST) AS b FROM (SELECT SUM(x) OVER \
             (ORDER BY x ASC NULLS LAST) AS z FROM UNNEST([3, NULL, 1]) x)",
            RANGE_NULLS_LAST,
        ),
    ]);
}
