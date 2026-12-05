use super::{ACCEPTED_OUTRIGHT, assert_service_replies, err};
use bigquerysql::AnalysisKind;

// The sentences are pinned in smallquery's spectests (testdata/query/value_table.yml).
#[test]
fn a_value_table_is_refused_unpositioned() {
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
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

// Nesting and duplicate or reserved field names are outside the value-table rules.
#[test]
fn a_named_struct_row_is_accepted() {
    assert_service_replies(&[
        ("SELECT AS STRUCT 1 AS a, 2 AS b", ACCEPTED_OUTRIGHT),
        ("SELECT AS VALUE STRUCT(1 AS a)", ACCEPTED_OUTRIGHT),
        ("SELECT AS STRUCT 1 AS a, 2 AS a", ACCEPTED_OUTRIGHT),
        ("SELECT AS STRUCT 1 AS `a b`", ACCEPTED_OUTRIGHT),
        ("SELECT AS STRUCT 1 AS _partition_date", ACCEPTED_OUTRIGHT),
        ("SELECT AS VALUE STRUCT(STRUCT(1) AS a)", ACCEPTED_OUTRIGHT),
        (
            "SELECT AS VALUE STRUCT([STRUCT(1)] AS a)",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_column_definition_list_over_a_value_table_is_refused() {
    assert_service_replies(&[(
        "CREATE TABLE tt (a INT64) AS SELECT AS STRUCT 1 AS a",
        "Column definition list cannot be specified when creating a value table at [1:17]",
    )]);
}
