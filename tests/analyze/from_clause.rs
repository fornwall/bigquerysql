use super::{ACCEPTED, assert_outcomes_against, rejected};
use bigquerysql::AnalysisKind;
use bigquerysql::ErrorKind;

const IMPLICIT_HEAD_SUBQUERY: &str =
    "(SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s))";

const VALUE_TABLE_SUBQUERY: &str = "(SELECT AS STRUCT STRUCT([1,2] AS sweep) AS sq_scratch) AS vt";

const COLUMN_HEAD_REFUSAL: &str = "Aliases referenced in the from clause must refer to preceding \
     scans, and cannot refer to columns on those scans. sq_scratch refers to a column and must \
     be qualified with a table name.";

const FIELD_HEAD_REFUSAL: &str = "Aliases referenced in the from clause must refer to preceding \
     scans, and cannot refer to columns or fields on those scans. sq_scratch refers to a field \
     and must be qualified with a table name.";

/// Pins each `(sql, refusal, position)` as BigQuery's reply, refused for what the head is
/// rather than as a missing table.
#[track_caller]
fn assert_head_refusals(cases: &[(String, &str, &str)]) {
    for (sql, refusal, at) in cases {
        let error = rejected(sql);
        assert_eq!(
            error.to_string(),
            format!("{refusal} at [{at}]"),
            "for `{sql}`"
        );
        assert_ne!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::TableNotFound),
            "for `{sql}`"
        );
    }
}

// A star-expanded column is implicit and a value table's field is not a range variable, so
// neither may head a FROM-clause path; written out or reached through an alias, both may.
#[test]
fn an_implicit_column_or_field_cannot_head_an_array_path() {
    assert_head_refusals(&[
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:93",
        ),
        (
            format!("SELECT (SELECT COUNT(*) FROM sq_scratch.sweep) FROM {IMPLICIT_HEAD_SUBQUERY}"),
            COLUMN_HEAD_REFUSAL,
            "1:30",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} LEFT JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:102",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:91",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:103",
        ),
        (
            format!(
                "SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} WHERE EXISTS(SELECT 1 FROM \
                 sq_scratch.sweep)"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:119",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, sq_scratch.sweep WITH OFFSET"),
            COLUMN_HEAD_REFUSAL,
            "1:93",
        ),
        (
            format!("SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY} AS t, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:98",
        ),
        (
            format!("FROM {IMPLICIT_HEAD_SUBQUERY} |> WHERE TRUE |> JOIN sq_scratch.sweep ON TRUE"),
            COLUMN_HEAD_REFUSAL,
            "1:105",
        ),
        (
            format!(
                "CREATE VIEW sq_scratch.review_v AS SELECT 1 FROM {IMPLICIT_HEAD_SUBQUERY}, \
                 sq_scratch.sweep"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:128",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY}, sq_scratch.sweep"),
            FIELD_HEAD_REFUSAL,
            "1:78",
        ),
        (
            format!("SELECT 1 FROM {VALUE_TABLE_SUBQUERY} CROSS JOIN sq_scratch.sweep"),
            FIELD_HEAD_REFUSAL,
            "1:88",
        ),
    ]);
}

const RENAMED_HEAD_PIPELINE: &str = "FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS other) AS s)) \
     |> RENAME other AS sq_scratch |> JOIN sq_scratch.sweep ON TRUE";

const SET_OPERATION_OVER_IMPLICIT_HEADS: &str = "SELECT 1 FROM (SELECT s.* FROM (SELECT STRUCT(STRUCT([1,2] AS sweep) AS sq_scratch) AS s) \
     UNION ALL SELECT s.* FROM (SELECT STRUCT(STRUCT([3] AS sweep) AS sq_scratch) AS s)), \
     sq_scratch.sweep";

// Upstream's `NameList::MergeFrom` marks a renamed column explicit and would accept both RENAME
// rows; BigQuery refuses them.
#[test]
fn implicitness_survives_rename_set_operations_and_with() {
    assert_head_refusals(&[
        (
            RENAMED_HEAD_PIPELINE.to_string(),
            COLUMN_HEAD_REFUSAL,
            "1:116",
        ),
        (
            format!(
                "FROM {IMPLICIT_HEAD_SUBQUERY} |> RENAME sq_scratch AS sq_scratch \
                 |> JOIN sq_scratch.sweep ON TRUE"
            ),
            COLUMN_HEAD_REFUSAL,
            "1:126",
        ),
        (
            SET_OPERATION_OVER_IMPLICIT_HEADS.to_string(),
            COLUMN_HEAD_REFUSAL,
            "1:176",
        ),
        (
            format!("WITH q AS {IMPLICIT_HEAD_SUBQUERY} SELECT 1 FROM q, sq_scratch.sweep"),
            COLUMN_HEAD_REFUSAL,
            "1:105",
        ),
    ]);
}

// An aliased or unaliased range variable over a value table is the value itself, and the
// value table names no column.
#[test]
fn a_catalog_value_tables_range_variable_is_the_value_itself() {
    use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new("ints", vec![Column::new("value", Type::Int64)]).value_table())
        .with_table(
            SimpleTable::new(
                "pairs",
                vec![Column::new(
                    "value",
                    Type::Struct(
                        vec![
                            StructField::named("a", Type::Int64),
                            StructField::named("b", Type::String),
                        ]
                        .into(),
                    ),
                )],
            )
            .value_table(),
        )
        .with_table(SimpleTable::new(
            "plain",
            vec![Column::new("a", Type::Int64)],
        ));
    assert_outcomes_against(
        &catalog,
        &[
            ("SELECT t + 1 AS v FROM ints t", ACCEPTED),
            ("SELECT t.a FROM pairs t", ACCEPTED),
            ("SELECT t FROM plain t", ACCEPTED),
            ("SELECT ints + 1 AS v FROM ints", ACCEPTED),
            ("SELECT a FROM pairs", ACCEPTED),
            (
                "SELECT value FROM ints",
                "Unrecognized name: value at [1:8]",
            ),
        ],
    );
    // An ordinary table's range variable is a STRUCT row.
    let ordinary = bigquerysql::analyze("SELECT plain + 1 FROM plain", &catalog)
        .unwrap_err()
        .message()
        .to_string();
    assert!(
        ordinary.starts_with(
            "No matching signature for operator +\n  Argument types: STRUCT<a INT64>, INT64\n"
        ),
        "{ordinary:?}"
    );
}
