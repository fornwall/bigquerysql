use super::{ACCEPTED, analyzed, assert_outcomes, rejected, resolved};
use bigquerysql::AnalysisKind;
use bigquerysql::ErrorKind;
use bigquerysql::resolved::Statement;

#[test]
fn create_table_resolves_its_column_definitions() {
    assert!(!resolved("CREATE TABLE t1 (x INT64)").contains("not_null"));
}

#[test]
fn a_column_carries_the_type_parameters_of_itself_and_its_subfields() {
    let accepted = [
        "CREATE TABLE sq_scratch.tp10 (s BIGNUMERIC(5, 2))",
        "CREATE TABLE sq_scratch.tp18 (n BIGNUMERIC(5))",
        "CREATE TABLE sq_scratch.s21 (n NUMERIC(29, 0))",
        "CREATE TABLE sq_scratch.s23 (n NUMERIC(38, 9))",
        "CREATE TABLE sq_scratch.t6 (s STRING(0x5))",
        "CREATE TABLE sq_scratch.q17 (s STRING(10)) AS (SELECT 'abcdefghijklmn' AS s)",
        "CREATE TABLE sq_scratch.rm (n NUMERIC(5, 2) OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
    ];
    assert_outcomes(&accepted.map(|sql| (sql, ACCEPTED)));
    for sql in accepted {
        assert!(resolved(sql).contains("type_parameters: ("), "for `{sql}`");
    }
    assert!(!resolved("CREATE TABLE t1 (x STRING)").contains("type_parameters"));
}

#[test]
fn an_external_table_keeps_its_options_for_execution() {
    for option in ["skip_leading_rows", "SKIP_LEADING_ROWS"] {
        let Statement::CreateExternalTable(create) = analyzed(&format!(
            "CREATE EXTERNAL TABLE et OPTIONS(format='CSV', uris=['gs://b/y'], {option}=5)"
        )) else {
            panic!("expected an external table statement");
        };
        assert_eq!(create.base.option_list.len(), 3);
        assert_eq!(create.base.option_list[2].name, option);
    }
}

#[test]
fn an_external_table_column_takes_only_a_description_from_its_tables_options() {
    // BigQuery dry runs on 2026-12-09.
    let table = "OPTIONS (format = 'CSV', uris = ['gs://sq-probe-bucket/b.csv'])";
    let cases = [
        ("(a INT64 OPTIONS(description = 'd'))", ACCEPTED),
        (
            "(a INT64 OPTIONS(description = CONCAT('a', 'b')))",
            ACCEPTED,
        ),
        ("(a INT64 NOT NULL OPTIONS(description = 'd'))", ACCEPTED),
        // A name from the table's own list is known at a column, but refused there.
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(Tags = [('a', 'b')]))",
            "Unsupported option 'Tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(uris = NULL))",
            "Unsupported option 'uris' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(format = 'CSV', tags = [('a', 'b')]))",
            "Unsupported option 'format' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')], tags = [('a', 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(tags = [(CAST(CURRENT_DATE() AS STRING), 'b')]))",
            "Unsupported option 'tags' in OPTIONS for field a",
        ),
        (
            "(a STRUCT<x INT64 OPTIONS(tags = [('a', 'b')])>)",
            "Unsupported option 'tags' in OPTIONS for field a.x",
        ),
        // Columns are checked last to first.
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')]), b INT64 OPTIONS(format = 'CSV'))",
            "Unsupported option 'format' in OPTIONS for field b",
        ),
        // A name only a native table's list holds is unknown, which is reported first.
        (
            "(a NUMERIC OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
            "Unknown option: rounding_mode at [1:61]",
        ),
        (
            "(a INT64 OPTIONS(tags = [('a', 'b')], nope = 1))",
            "Unknown option: nope at [1:80]",
        ),
        (
            "(a INT64 OPTIONS(format = 1))",
            "Option format value has type INT64 which cannot be coerced to expected type STRING \
             at [1:68]",
        ),
        (
            "(a INT64 OPTIONS(description = 'a', description = 'b'))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "(a INT64 OPTIONS(description = (SELECT 'x')))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in OPTIONS for field a",
        ),
        // The checks every created column gets apply too, in the same order.
        (
            "(a STRING(MAX) OPTIONS(tags = [('a', 'b')]))",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "(a ARRAY<INT64 OPTIONS(description = 'd')>)",
            "OPTIONS cannot be applied to the ARRAY element in field 'a'; please move it to \
             after ARRAY<>.",
        ),
        (
            "(a ARRAY<INT64> NOT NULL)",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "(a STRING COLLATE 'binary')",
            "Collation 'binary' is unsupported.",
        ),
    ];
    let statements = cases.map(|(columns, outcome)| {
        (
            format!("CREATE EXTERNAL TABLE sq_scratch.probe_t {columns} {table}"),
            outcome,
        )
    });
    assert_outcomes(
        &statements
            .each_ref()
            .map(|(sql, outcome)| (sql.as_str(), *outcome)),
    );
}

#[test]
fn a_temp_external_table_is_refused_before_anything_resolves() {
    let cases = [
        "CREATE TEMP EXTERNAL TABLE et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMPORARY EXTERNAL TABLE a.b.et (x INT64) OPTIONS(uris=['gs://b/y'])",
        "CREATE OR REPLACE TEMP EXTERNAL TABLE IF NOT EXISTS et OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et LIKE t OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, x STRING) OPTIONS(uris=['gs://b/y'])",
        "CREATE TEMP EXTERNAL TABLE et (x INT64, PRIMARY KEY(x)) OPTIONS(uris=['gs://b/y'])",
    ];
    assert_outcomes(
        &cases.map(|sql| (sql, "CREATE TEMP EXTERNAL TABLE is not supported at [1:1]")),
    );
    for sql in cases {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
    }
}
