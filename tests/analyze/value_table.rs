use super::{ACCEPTED, assert_outcomes, rejected};
use bigquerysql::AnalysisKind;
use bigquerysql::ErrorKind;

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
        let error = rejected(sql);
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

// Nesting and duplicate or reserved field names are outside the value-table rules.
#[test]
fn a_named_struct_row_is_accepted() {
    assert_outcomes(&[
        ("SELECT AS STRUCT 1 AS a, 2 AS b", ACCEPTED),
        ("SELECT AS VALUE STRUCT(1 AS a)", ACCEPTED),
        ("SELECT AS STRUCT 1 AS a, 2 AS a", ACCEPTED),
        ("SELECT AS STRUCT 1 AS `a b`", ACCEPTED),
        ("SELECT AS STRUCT 1 AS _partition_date", ACCEPTED),
        ("SELECT AS VALUE STRUCT(STRUCT(1) AS a)", ACCEPTED),
        ("SELECT AS VALUE STRUCT([STRUCT(1)] AS a)", ACCEPTED),
    ]);
}

#[test]
fn a_column_definition_list_over_a_value_table_is_refused() {
    assert_outcomes(&[(
        "CREATE TABLE tt (a INT64) AS SELECT AS STRUCT 1 AS a",
        "Column definition list cannot be specified when creating a value table at [1:17]",
    )]);
}

#[test]
fn a_value_table_is_checked_after_call_rules_and_before_ddl_rules() {
    assert_outcomes(&[
        (
            "SELECT AS VALUE SAFE.SUM(x) FROM t",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "SELECT AS VALUE COUNT(DISTINCT STRUCT(x AS a)) FROM t",
            "Aggregate functions with DISTINCT cannot be used with arguments of \
                   type STRUCT",
        ),
        (
            "SELECT AS VALUE BIT_AND(DISTINCT x) OVER () FROM t",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE tt AS SELECT AS STRUCT 1",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE TABLE tt AS SELECT AS STRUCT SAFE.SUM(x) AS a FROM t",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
        (
            "CREATE TABLE tt OPTIONS(description='a', description='b') \
                  AS SELECT AS STRUCT 1 AS a",
            "CREATE TABLE AS SELECT AS [VALUE|STRUCT] is unsupported",
        ),
    ]);
}
