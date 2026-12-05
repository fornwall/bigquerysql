use super::{catalog, err};
use bigquerysql::AnalysisKind;
use bigquerysql::analyze;

#[test]
fn a_value_table_is_refused_where_bigquery_has_no_value_tables() {
    for sql in [
        "SELECT AS VALUE 5",
        "SELECT AS VALUE [STRUCT(1 AS a, 2)]",
        "SELECT AS VALUE [STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d)]",
        "SELECT AS VALUE 5 UNION ALL SELECT 6",
        "SELECT AS STRUCT 1",
        "SELECT AS VALUE STRUCT(1)",
        "CREATE TABLE tt AS SELECT AS STRUCT 1 AS a",
        "CREATE TABLE tt AS SELECT AS VALUE STRUCT(1 AS a)",
        "CREATE OR REPLACE VIEW vv AS SELECT AS VALUE STRUCT(1 AS a)",
    ] {
        let error = err(sql);
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(
            error.span(),
            None,
            "for `{sql}` — the service's reply carries no position; the sentences are pinned \
             in smallquery-spectests' testdata/query/value_table.yml"
        );
    }

    for sql in [
        "SELECT AS STRUCT 1 AS a, 2 AS b",
        "SELECT AS VALUE STRUCT(1 AS a)",
        "SELECT AS STRUCT 1 AS a, 2 AS a",
        "SELECT AS STRUCT 1 AS `a b`",
        "SELECT AS STRUCT 1 AS _partition_date",
        "SELECT AS VALUE STRUCT(STRUCT(1) AS a)",
        "SELECT AS VALUE STRUCT([STRUCT(1)] AS a)",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "`{sql}` is one the live service accepts (dry-run 2026-07-31): the nesting and the \
             duplicate and reserved field names are all outside these rules' reach"
        );
    }
}

#[test]
fn a_column_definition_list_over_a_value_table_is_refused_by_the_resolver() {
    assert_eq!(
        err("CREATE TABLE tt (a INT64) AS SELECT AS STRUCT 1 AS a").bigquery_string(),
        "Column definition list cannot be specified when creating a value table at [1:17]",
        "this one carries a position, so it is upstream's own gate and not a service rule"
    );
}
