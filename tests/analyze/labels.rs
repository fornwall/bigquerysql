//! Resource labels set through `OPTIONS(labels = ...)`, measured on BigQuery dry runs on
//! 2026-12-06. A refusal names no position; tables BigQuery reads are replaced by the fixture's.

use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::*;
use bigquerysql::catalog::{CatalogError, DdlOptionEvaluation};

const UPPER_KEY: &str = "Label key \"A\" has invalid characters.";

#[test]
fn a_refused_label_is_an_invalid_value() {
    // Measured 2026-12-06: the dry run's reason is `invalid`, not `invalidQuery`, and a script
    // step reports `Invalid value: Label key "A" has invalid characters. at [1:7]`.
    let error = err("CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')])");
    assert_eq!(
        (error.analysis_kind(), error.span(), error.message()),
        (Some(AnalysisKind::InvalidOptionValue), None, UPPER_KEY)
    );
}

#[test]
fn every_resource_that_keeps_labels_checks_them() {
    assert_service_replies(&[
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp OPTIONS(labels=[('A','b')]) AS SELECT 1 AS a",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp LIKE t OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE OR REPLACE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE IF NOT EXISTS t (a INT64) OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE VIEW zz_lpv OPTIONS(labels=[('A','b')]) AS SELECT 1 AS a",
            UPPER_KEY,
        ),
        (
            "CREATE OR REPLACE VIEW zz_lpv OPTIONS(labels=[('A','b')]) AS SELECT 1 AS a",
            UPPER_KEY,
        ),
        (
            "CREATE MATERIALIZED VIEW zz_lpmv OPTIONS(labels=[('A','b')]) AS SELECT x FROM t",
            UPPER_KEY,
        ),
        (
            "CREATE SCHEMA zz_lps OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE SCHEMA IF NOT EXISTS sq_scratch OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        ("ALTER TABLE t SET OPTIONS(labels=[('A','b')])", UPPER_KEY),
        (
            "ALTER TABLE IF EXISTS zz_no_such SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER TABLE zz_no_such SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        ("ALTER VIEW t SET OPTIONS(labels=[('A','b')])", UPPER_KEY),
        (
            "ALTER VIEW IF EXISTS zz_no_such SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS zz_no_such SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER MODEL IF EXISTS zz_no_such SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER SCHEMA IF EXISTS zz_no_such_ds SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER EXTERNAL SCHEMA zz_no_such_ext SET OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE EXTERNAL SCHEMA zz_lpes OPTIONS(external_source=\
             'google-cloudspanner:/projects/p/instances/i/databases/d', location='US', \
             labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "LOAD DATA INTO zz_lpl (a INT64) OPTIONS(labels=[('A','b')]) FROM FILES(\
             format='CSV', uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'])",
            UPPER_KEY,
        ),
        (
            "LOAD DATA INTO zz_lpl OPTIONS(labels=[('A','b')]) FROM FILES(format='CSV', \
             uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'])",
            UPPER_KEY,
        ),
        // A clone or copy keeps its source's labels and leaves the written ones unchecked.
        (
            "CREATE TABLE zz_lp COPY t OPTIONS(labels=[('A','b')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp CLONE t OPTIONS(labels=[('A','b')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE SNAPSHOT TABLE zz_lpsn CLONE t OPTIONS(labels=[('A','b')])",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn label_keys_and_values_are_short_lowercase_words() {
    let key = "k".repeat(63);
    let value = "v".repeat(63);
    assert_service_replies(&[
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=NULL)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a-b_c1','x-y_z2')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','1')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','-')])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            &format!("CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('{key}','{value}')])"),
            ACCEPTED_OUTRIGHT,
        ),
        (
            &format!("CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','{value}v')])"),
            &format!("Label value \"{value}v\" has invalid characters."),
        ),
        (
            &format!("CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('{key}k','b')])"),
            &format!("Label key \"{key}k\" has invalid characters."),
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','b c')])",
            "Label value \"b c\" has invalid characters.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a.b','c')])",
            "Label key \"a.b\" has invalid characters.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','b'),('a','b')])",
            "Label key \"a\" is not unique within this resource.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a','b'),('A','c')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(LABELS=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[STRUCT('A' AS k, 'b' AS v)])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=ARRAY<STRUCT<STRING, STRING>>\
             [('A','b')])",
            UPPER_KEY,
        ),
        // A NULL element sets no label.
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[CAST(NULL AS STRUCT<STRING, STRING>)])",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=\
             [CAST(NULL AS STRUCT<STRING, STRING>), ('A','b')])",
            UPPER_KEY,
        ),
        // A repeated option answers first.
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], labels=[('a','b')])",
            "'labels' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE SCHEMA zz_lps OPTIONS(labels=[('A','b')], labels=[('a','b')])",
            "'labels' is specified more than once in schema OPTIONS",
        ),
    ]);
}

#[test]
fn labels_answer_after_option_values_and_field_names_and_before_clustering() {
    assert_service_replies(&[
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], default_rounding_mode='x')",
            "'x' is not a valid value; failed to set 'default_rounding_mode' in table OPTIONS",
        ),
        (
            "CREATE TABLE zz_lp (d DATE) PARTITION BY d \
             OPTIONS(labels=[('A','b')], partition_expiration_days=-1)",
            "partition_expiration_days value in table OPTIONS must be positive",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], partition_expiration_days=1)",
            "partition_expiration_days value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], description=(SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in table OPTIONS",
        ),
        (
            "CREATE TABLE zz_lp (a STRING COLLATE 'binary') OPTIONS(labels=[('A','b')])",
            "Collation 'binary' is unsupported.",
        ),
        (
            "CREATE TABLE zz_lp (a ARRAY<INT64>) CLUSTER BY a OPTIONS(labels=[('A','b')])",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE zz_lp CLUSTER BY x, x OPTIONS(labels=[('A','b')]) AS SELECT 1 AS x",
            "Same column cannot be used multiple times as clustering column: 'x'",
        ),
        (
            "CREATE VIEW zz_lpv OPTIONS(labels=[('A','b')]) AS SELECT COLLATE('a', 'binary') AS x",
            "Collation 'binary' is unsupported.",
        ),
        (
            "ALTER TABLE t SET OPTIONS(labels=[('A','b')]), SET OPTIONS(description='x')",
            "ALTER TABLE supports only one SET OPTIONS action",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(labels=[('A','b')], \
             default_partition_expiration_days=-1)",
            "default_partition_expiration_days value in OPTIONS must be positive",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(labels=[('A','b')], \
             storage_billing_model='invalid')",
            "'invalid' is not a valid value; failed to set 'storage_billing_model' in schema \
             OPTIONS",
        ),
        // Later rules.
        (
            "CREATE TABLE zz_lp (a INT64, b INT64, c INT64, d INT64, e INT64) \
             CLUSTER BY a, b, c, d, e OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64, b INT64) CLUSTER BY a, b, a OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a BYTES) CLUSTER BY a OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64, PRIMARY KEY () NOT ENFORCED) \
             OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) PARTITION BY RANGE_BUCKET(a, \
             GENERATE_ARRAY(0, 100000000, 1)) OPTIONS(labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], \
             expiration_timestamp=TIMESTAMP '2000-01-01')",
            UPPER_KEY,
        ),
        (
            "CREATE MATERIALIZED VIEW zz_lpmv OPTIONS(labels=[('A','b')], \
             max_staleness=INTERVAL 1 MINUTE) AS SELECT x FROM t",
            UPPER_KEY,
        ),
        (
            "CREATE SCHEMA zz_lps OPTIONS(labels=[('A','b')], max_time_travel_hours=1)",
            UPPER_KEY,
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(labels=[('A','b')], max_time_travel_hours=1)",
            UPPER_KEY,
        ),
    ]);
}

#[test]
fn a_schema_s_short_table_expiration_answers_before_created_labels_and_after_altered_ones() {
    assert_service_replies(&[
        (
            "CREATE SCHEMA zz_lps OPTIONS(labels=[('A','b')], default_table_expiration_days=0.001)",
            "Table expiration is less than 3600000ms",
        ),
        (
            "CREATE SCHEMA zz_lps OPTIONS(default_table_expiration_days=0.001, labels=[('A','b')])",
            "Table expiration is less than 3600000ms",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(labels=[('A','b')], \
             default_table_expiration_days=0.001)",
            UPPER_KEY,
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(default_table_expiration_days=0.001, \
             labels=[('A','b')])",
            UPPER_KEY,
        ),
        (
            "ALTER SCHEMA IF EXISTS zz_no_such_ds SET OPTIONS(labels=[('A','b')], \
             default_table_expiration_days=0.001)",
            UPPER_KEY,
        ),
    ]);
}

#[test]
fn some_rules_bigquery_orders_before_labels_are_not_modelled() {
    assert_diverging_replies(&[
        (
            "CREATE VIEW zz_lpv OPTIONS(labels=[('A','b')], privacy_policy='x') AS SELECT 1 AS a",
            UPPER_KEY,
            "Privacy Policy JSON is malformed.",
        ),
        (
            "ALTER TABLE t SET OPTIONS(labels=[('A','b')], default_rounding_mode='x')",
            UPPER_KEY,
            "'x' is not a valid value; failed to set 'default_rounding_mode' in table OPTIONS",
        ),
        (
            "ALTER VIEW t SET OPTIONS(labels=[('A','b')], use_longest_match=true)",
            UPPER_KEY,
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')], storage_uri='gs://x/y')",
            UPPER_KEY,
            "BigQuery tables for Apache Iceberg requires one connection specified by WITH \
             CONNECTION clause.",
        ),
        (
            "CREATE EXTERNAL TABLE zz_lpe (a INT64) OPTIONS(format='CSV', \
             uris=['gs://sq-nope/x.csv'], labels=[('A','b')])",
            ACCEPTED_OUTRIGHT,
            "Unknown option: labels at [1:102]",
        ),
    ]);
}

/// Evaluates every computed DDL option to one label whose key and value are given, `None`
/// standing for `NULL`.
struct EvaluatesToOneLabel(Option<&'static str>, Option<&'static str>);

impl CatalogAnswers for EvaluatesToOneLabel {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn evaluate_ddl_option(&self, _value: &r::Expr) -> Result<DdlOptionEvaluation, CatalogError> {
        let text =
            |text: Option<&str>| text.map_or(r::Value::Null, |text| r::Value::String(text.into()));
        Ok(DdlOptionEvaluation::Evaluated(r::Value::Array(vec![
            r::Value::Struct(vec![text(self.0), text(self.1)]),
        ])))
    }
}

#[test]
fn a_computed_label_value_is_judged_once_the_catalog_evaluates_it() {
    // BigQuery evaluates each value; a NULL key or value is empty.
    let cases = [
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=IF(TRUE, [('A','b')], NULL))",
            EvaluatesToOneLabel(Some("A"), Some("b")),
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[(CAST(NULL AS STRING),'b')])",
            EvaluatesToOneLabel(None, Some("b")),
            "Label key \"\" has invalid characters.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A',CAST(NULL AS STRING))])",
            EvaluatesToOneLabel(Some("A"), None),
            UPPER_KEY,
        ),
    ];
    for (sql, catalog, service) in cases {
        let error = request(sql, &StubCatalog(catalog)).unwrap_err();
        assert_eq!(error.bigquery_string(), service, "for `{sql}`");
        // Without an evaluating catalog the value passes unjudged.
        assert_diverging_replies(&[(sql, ACCEPTED_OUTRIGHT, service)]);
    }
    let accepted = request(
        "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a',CAST(NULL AS STRING))])",
        &StubCatalog(EvaluatesToOneLabel(Some("a"), None)),
    );
    assert!(accepted.is_ok(), "{accepted:?}");
}
