use super::{
    ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_replies_against, assert_resolves,
    assert_service_replies, assert_unsupported,
};
use bigquerysql::{Error, SimpleCatalog, catalog::SimpleModel};

const SCHEMA_PARTITION_BY: &str = "PARTITION BY expression must be _PARTITIONDATE, \
    DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), DATE_TRUNC(<date_column>, \
    MONTH/YEAR), or RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, <int64_value>[, \
    <int64_value>]))";
const ICEBERG_LOAD: &str =
    "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.";
const NO_SUCH_DATASET: &str =
    "Not found: Dataset bigquerytest-503519:no_such_ds was not found in location US";

#[test]
fn export_data_checks_uri_then_query_then_options_then_format() {
    assert_service_replies(&[
        (
            "EXPORT DATA OPTIONS(zz_not_an_option = 1) AS SELECT * FROM no_such_table",
            "Option 'uri' is missing or empty.",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', format = 'CSV', zz_not_an_option = 1) AS \
             SELECT * FROM no_such_table",
            "Table not found: no_such_table at [1:100]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', format = 'CSV', zz_not_an_option = 1) AS \
             SELECT 1 AS a",
            "Unknown option: zz_not_an_option at [1:61]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', zz_not_an_option = 1) AS SELECT 1 AS a",
            "Unknown option: zz_not_an_option at [1:45]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv') AS SELECT 1 AS a",
            "Option 'format' is missing or empty.",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', format = 'CSV') AS SELECT 1 AS a, 2 AS a",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn export_data_checks_a_repeated_option_after_the_map() {
    assert_service_replies(&[
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', uri = 'gs://b/y-*.csv', \
             zz_not_an_option = 1) AS SELECT 1 AS a",
            "Unknown option: zz_not_an_option at [1:69]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', uri = 'gs://b/y-*.csv') AS SELECT 1 AS a",
            "'uri' is specified more than once in EXPORT DATA OPTIONS",
        ),
        // The repeated name is reported folded, not as written.
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', URI = 'gs://b/y-*.csv') AS SELECT 1 AS a",
            "'uri' is specified more than once in EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', uri = 'gs://b/y-*.csv', format = 'CSV') \
             AS SELECT * FROM no_such_table",
            "Table not found: no_such_table at [1:102]",
        ),
    ]);
}

#[test]
fn export_data_refuses_a_connection_first() {
    assert_service_replies(&[(
        "EXPORT DATA WITH CONNECTION c OPTIONS(zz_not_an_option = 1) AS SELECT 1",
        "EXPORT DATA doesn't support using a Connection for the current storage",
    )]);
}

#[test]
fn export_data_evaluates_uri_before_everything_else() {
    assert_service_replies(&[
        (
            "EXPORT DATA OPTIONS(uri = CONCAT('gs://zq-bucket/', LPAD('a', 3), '/*.csv'), \
             format = 'CSV') AS SELECT missing_name",
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 1, format = 'CSV') AS SELECT missing_name",
            "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:27]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = IF(ARRAY_INCLUDES([1], 1), 'gs://zq-bucket/x/*.csv', \
             'gs://zq-bucket/x/*.csv'), format = 'CSV') AS SELECT 1 AS x",
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = IF(ARRAY_FIRST([1]) IS NULL, 'gs://zq-bucket/x/*.csv', \
             'gs://zq-bucket/x/*.csv'), format = 'CSV') AS SELECT 1 AS x",
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = CONCAT('gs://zq-bucket/', CAST(ML.LP_NORM([1]) AS STRING), \
             '/*.csv'), format = 'CSV') AS SELECT 1 AS x",
            "Function not found: ML.LP_NORM; failed to set 'uri' in OPTIONS() at [1:58]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = foo, format = 'CSV') AS SELECT 1 AS x",
            "Unrecognized name: foo; failed to set 'uri' in OPTIONS() at [1:27]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = GREATEST(COLLATE('gs://zq-bucket/x/*.csv', 'und:ci'), 'a'), \
             format = 'CSV') AS SELECT 1 AS x",
            "Collation is not supported for function: greatest; failed to set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA WITH CONNECTION `us.zq_conn` OPTIONS(uri = LPAD('gs://zq-bucket/x/*.csv', \
             3), format = 'CSV') AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(field_delimiter = CAST(RAND() AS STRING), uri = \
             LPAD('gs://zq-bucket/x/*.csv', 3), format = 'CSV') AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', uri = \
             LPAD('gs://zq-bucket/y/*.csv', 3), format = 'CSV') AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
    ]);
}

#[test]
fn export_data_evaluates_other_options_after_the_query() {
    assert_service_replies(&[
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = LPAD('CSV', 3)) AS \
             SELECT missing_name",
            "Unrecognized name: missing_name at [1:88]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = LPAD('CSV', 3)) AS \
             SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to evaluate 'format' in EXPORT DATA \
             OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             LPAD(',', 1)) AS SELECT IF(ARRAY_INCLUDES([1], 1), 'a', 'b') AS x",
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "EXPORT DATA OPTIONS(uri = IF(CEILING(1.5) = 2, 'gs://zq-bucket/x/*.csv', \
             'gs://zq-bucket/y/*.csv'), format = 'CSV') AS SELECT 1 AS x",
            "Unsupported built-in function: ceiling; failed to evaluate 'uri' in EXPORT DATA \
             OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', field_delimiter = LPAD(',', 1), \
             uri = 'gs://zq-bucket/y/*.csv', format = 'CSV') AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', field_delimiter = LPAD(',', 1)) \
             AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             CAST(RAND() AS STRING), header = (LPAD('a', 1) = 'a')) AS SELECT 1 AS x",
            "Found unsupported function call 'RAND'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', header = \
             (LPAD('a', 1) = 'a'), field_delimiter = CAST(RAND() AS STRING)) AS SELECT 1 AS x",
            "Found unsupported function call 'LPAD'; failed to evaluate 'header' in EXPORT DATA \
             OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             CAST(ML.LP_NORM([1]) AS STRING)) AS SELECT 1 AS x",
            "Found unsupported function call 'BIGQUERYGOOGLESQL:ML.LP_NORM'; failed to evaluate \
             'field_delimiter' in EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             IF(ARRAY_FIRST([1]) IS NULL, ',', ';')) AS SELECT 1 AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             IF(ARRAY_INCLUDES([1], 1), ',', ';')) AS SELECT 1 AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "EXPORT DATA OPTIONS(uri = IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), \
             'gs://zq-bucket/x/*.csv', 'gs://zq-bucket/y/*.csv'), format = 'CSV') AS SELECT 1 \
             AS x",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://zq-bucket/x/*.csv', format = 'CSV', field_delimiter = \
             foo) AS SELECT 1 AS x",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn export_model_checks_names_then_connection_then_values_then_model() {
    let with_a_model = SimpleCatalog::new().with_model(SimpleModel::new(["ds", "m"]));
    assert_replies_against(
        &with_a_model,
        &[
            (
                "EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(zz_not_an_option = 1)",
                "unsupported option zz_not_an_option",
            ),
            (
                "EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(uri = 1)",
                "EXPORT MODEL statement does not support WITH CONNECTION clause.",
            ),
            (
                "EXPORT MODEL ds.no_such_model OPTIONS(uri = 1)",
                "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:45]",
            ),
            (
                "EXPORT MODEL ds.no_such_model OPTIONS(uri = 'gs://b/m')",
                "Model not found: ds.no_such_model at [1:14]",
            ),
            (
                "EXPORT MODEL ds.no_such_model",
                "Model not found: ds.no_such_model at [1:14]",
            ),
            ("EXPORT MODEL ds.m", ACCEPTED_OUTRIGHT),
            (
                "EXPORT MODEL ds.m OPTIONS(uri = 'gs://b/m')",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn export_table_metadata_refuses_connection_then_table() {
    // No catalog table is an Apache Iceberg table, so every resolved table is refused.
    assert_service_replies(&[
        (
            "EXPORT TABLE METADATA FROM no_such_table WITH CONNECTION c",
            "EXPORT METADATA statement does not support WITH CONNECTION clause.",
        ),
        (
            "EXPORT TABLE METADATA FROM no_such_table",
            "Table not found: no_such_table at [1:28]",
        ),
        (
            "EXPORT TABLE METADATA FROM KeyValue OPTIONS(zz_not_an_option = 1)",
            "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg",
        ),
    ]);
}

#[test]
fn load_data_checks_from_files_before_table_options() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO no_such_ds.t FROM FILES(format = 'CSV', zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "LOAD DATA INTO no_such_ds.t FROM FILES(uris = 'gs://b/x.csv', format = 'CSV')",
            "Expected type ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at [1:47]",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(format = 'CSV', \
             zz_also_not = 1)",
            "unsupported option zz_also_not",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(format = 'CSV')",
            "required option uris missing",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Unknown option: zz_not_an_option at [1:29]",
        ),
    ]);
}

#[test]
fn load_data_option_lists_admit_different_names() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t OPTIONS(field_delimiter = ',') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Unsupported option 'field_delimiter' in table OPTIONS",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             field_delimiter = 1)",
            "Expected type STRING; found INT64; failed to set 'field_delimiter' in OPTIONS() at \
             [1:91]",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             description = 'x')",
            "unsupported option description",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(description = 'x') FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(uris = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Option uris value has type INT64 which cannot be coerced to expected type \
             ARRAY<STRING> at [1:36]",
        ),
        (
            "CREATE TABLE ds.t (a INT64) OPTIONS(uris = 1)",
            "Unknown option: uris at [1:37]",
        ),
    ]);
}

#[test]
fn a_load_data_option_type_mismatch_is_worded_per_list() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             skip_leading_rows = 'x')",
            "Expected type INT64; found STRING; failed to set 'skip_leading_rows' in OPTIONS() \
             at [1:93]",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(description = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:43]",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(kms_key_name = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
             [1:44]",
        ),
    ]);
}

#[test]
fn load_data_evaluates_from_files_options_in_written_order() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = \
             LPAD('CSV', 3))",
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = \
             IF(ARRAY_INCLUDES([1], 1), 'CSV', 'JSON'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'format' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = [IF(ARRAY_INCLUDES([1], 1), \
             'gs://zq-bucket/o.csv', 'gs://zq-bucket/p.csv')], format = 'CSV')",
            "Found unsupported function call 'ARRAY[...]'; failed to set 'uris' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = foo)",
            "Unrecognized name: foo; failed to set 'format' in OPTIONS() at [1:75]",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = \
             CAST(ML.LP_NORM([1]) AS STRING))",
            "Function not found: ML.LP_NORM; failed to set 'format' in OPTIONS() at [1:80]",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = 'CSV', \
             field_delimiter = CAST(RAND() AS STRING), skip_leading_rows = LENGTH(LPAD('a', 1)))",
            "Found unsupported function call 'RAND'; failed to set 'field_delimiter' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = 'CSV', \
             skip_leading_rows = LENGTH(LPAD('a', 1)), field_delimiter = CAST(RAND() AS STRING))",
            "Found unsupported function call 'LPAD'; failed to set 'skip_leading_rows' in \
             OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (format = LPAD('CSV', 3))",
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t (a INT64, a STRING) FROM FILES (uris = ['gs://zq-bucket/o.csv'], \
             format = LPAD('CSV', 3))",
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://zq-bucket/o.csv'], format = \
             LPAD('CSV', 3), zz_nope = 1)",
            "unsupported option zz_nope",
        ),
    ]);
}

#[test]
fn load_data_refuses_a_temp_table_after_option_names() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO TEMP TABLE t FROM FILES(format = 'CSV', zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "LOAD DATA INTO TEMP TABLE t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
            "Use of LOAD DATA statement with TEMP TABLE requires a script or session",
        ),
    ]);
}

#[test]
fn load_data_resolves_a_column_list_and_a_partitioning_clause() {
    assert_resolves(&[
        "LOAD DATA INTO ds.t (name STRING, post_abbr STRING) FROM FILES(uris = ['gs://b/x.csv'], \
         format = 'CSV')",
        "LOAD DATA OVERWRITE ds.t (a STRING) PARTITION BY DATE(_PARTITIONTIME) FROM FILES(uris = \
         ['gs://b/x.csv'], format = 'CSV')",
        "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
    ]);
}

#[test]
fn load_data_partitions_and_partition_columns_are_unsupported() {
    assert_unsupported(&[
        "LOAD DATA INTO ds.t PARTITIONS(x = 1) FROM FILES(uris = ['gs://b/x.csv'])",
        "LOAD DATA INTO ds.t OVERWRITE PARTITIONS(x = 1) FROM FILES(uris = ['gs://b/x.csv'])",
        "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv']) WITH PARTITION COLUMNS (p INT64)",
    ]);
}

#[test]
fn load_data_destination_is_checked_after_the_front_end() {
    // The service reads the destination right after the FROM FILES list; here the engine reads it
    // once analysis has passed, so only which of two refusals wins differs.
    assert_diverging_replies(&[
        (
            "LOAD DATA INTO no_such_ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Unknown option: zz_not_an_option at [1:37]",
            NO_SUCH_DATASET,
        ),
        (
            "LOAD DATA INTO no_such_ds.t OPTIONS(field_delimiter = ',') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Unsupported option 'field_delimiter' in table OPTIONS",
            NO_SUCH_DATASET,
        ),
        (
            "LOAD DATA INTO no_such_ds.t FROM FILES(format = 'CSV')",
            "required option uris missing",
            NO_SUCH_DATASET,
        ),
        (
            "LOAD DATA INTO no_such_ds.t (a INT64) PARTITION BY a FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            SCHEMA_PARTITION_BY,
            NO_SUCH_DATASET,
        ),
    ]);
    assert_service_replies(&[(
        "LOAD DATA INTO no_such_ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
         ['gs://b/x.csv'], format = 'CSV')",
        ICEBERG_LOAD,
    )]);
    assert_resolves(&[
        "LOAD DATA INTO no_such_ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
    ]);
}

#[test]
fn option_value_domains_are_not_checked() {
    // Unported: the accepted values are unmeasured beyond these spellings, so the rules are not
    // closed over their input domain.
    assert_diverging_replies(&[
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', format = 'NOT_A_FORMAT') AS SELECT 1 AS a",
            ACCEPTED_OUTRIGHT,
            "'NOT_A_FORMAT' is not a valid value; failed to set 'format' in EXPORT DATA OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x-*.csv', format = 'CSV', compression = \
             'NOT_A_CODEC') AS SELECT 1 AS a",
            ACCEPTED_OUTRIGHT,
            "'NOT_A_CODEC' is not a valid value; failed to set 'compression' in EXPORT DATA \
             OPTIONS",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             enable_list_inference = true)",
            ACCEPTED_OUTRIGHT,
            "enable_list_inference option not valid for format CSV.",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             enum_as_string = false)",
            ACCEPTED_OUTRIGHT,
            "enum_as_string option not valid for format CSV.",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'PARQUET', \
             field_delimiter = ',')",
            ACCEPTED_OUTRIGHT,
            "field_delimiter option not valid for format PARQUET.",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 'gs://b/x.csv', format = 'CSV') AS SELECT 1 AS a",
            ACCEPTED_OUTRIGHT,
            "Invalid uri specification. Option 'uri' value must be a wild card URI.",
        ),
    ]);
}

#[test]
fn load_data_refuses_iceberg_table_options_by_name() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            ICEBERG_LOAD,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(file_format = 'PARQUET') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            ICEBERG_LOAD,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(storage_uri = 'gs://b/x') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            ICEBERG_LOAD,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(table_format = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            ICEBERG_LOAD,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(format = 'CSV')",
            ICEBERG_LOAD,
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV', zz_not_an_option = 1)",
            "unsupported option zz_not_an_option",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
             'gs://b/x.csv', format = 'CSV')",
            "Expected type ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at [1:73]",
        ),
        (
            "LOAD DATA INTO ds.t OPTIONS(max_staleness = INTERVAL 1 HOUR) FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn load_data_checks_schema_partitioning_and_clustering() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t (a INT64) PARTITION BY a FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            SCHEMA_PARTITION_BY,
        ),
        (
            "LOAD DATA INTO ds.t (a DATE, b DATE) PARTITION BY a, b FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Only a single PARTITION BY expression is supported but found 2",
        ),
        (
            "LOAD DATA INTO ds.t (a INT64, b INT64, c INT64, d INT64, e INT64) CLUSTER BY a, b, \
             c, d, e FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "LOAD DATA INTO ds.t (a STRING COLLATE 'und:ci') CLUSTER BY a FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Fields specified for clustering cannot have collation. Invalid field: a.",
        ),
        (
            "LOAD DATA INTO ds.t (a ARRAY<INT64>) CLUSTER BY a FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "LOAD DATA INTO ds.t (a INTERVAL) CLUSTER BY a FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        (
            "LOAD DATA INTO ds.t (a TIME) CLUSTER BY a FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE ds.u (a TIME) CLUSTER BY a",
            "Field a has type TIME, which is not supported for clustering.",
        ),
    ]);
    let truncated_to_minutes =
        super::reply("CREATE TABLE ds.u (a TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(a, MINUTE)");
    assert_service_replies(&[(
        "LOAD DATA INTO ds.t (a TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(a, MINUTE) FROM \
         FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
        truncated_to_minutes.as_str(),
    )]);
}

#[test]
fn load_data_checks_a_repeated_clustering_column_first() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t (a INT64, b INT64) CLUSTER BY a, b, a FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Same column cannot be used multiple times as clustering column: 'a'",
        ),
        (
            "LOAD DATA INTO ds.t (a INT64) CLUSTER BY a, a, a, a, a FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Same column cannot be used multiple times as clustering column: 'a'",
        ),
    ]);
    // A schema creation words the repeat its own way and checks the field count first.
    assert_service_replies(&[
        (
            "CREATE TABLE ds.u (a INT64, b INT64) CLUSTER BY a, b, a",
            "Field can only appear once in clustering fields. Invalid field: a.",
        ),
        (
            "CREATE TABLE ds.u (a INT64) CLUSTER BY a, a, a, a, a",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
    ]);
}

#[test]
fn load_data_checks_column_annotations_but_not_a_table_collation() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t (a STRING COLLATE 'xx') FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "Collation 'xx' is unsupported.",
        ),
        (
            "LOAD DATA INTO ds.t (a STRUCT<b STRING COLLATE 'xx'>) FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')",
            "Collation 'xx' is unsupported.",
        ),
        (
            "LOAD DATA INTO ds.t (a ARRAY<INT64> NOT NULL) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "LOAD DATA INTO ds.t (a STRING(MAX)) FROM FILES(uris = ['gs://b/x.csv'], format = \
             'CSV')",
            "Field 'a' has unsupported type parameter MAX",
        ),
        (
            "LOAD DATA INTO ds.t (a INT64) COLLATE 'xx' FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn load_data_refuses_partition_options_without_partitioning() {
    assert_service_replies(&[
        (
            "LOAD DATA INTO ds.t (a INT64) OPTIONS(require_partition_filter = true) FROM \
             FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "LOAD DATA INTO ds.t (a INT64) OPTIONS(partition_expiration_days = 1) FROM \
             FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
            "partition_expiration_days value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "LOAD DATA INTO ds.t (a DATE) PARTITION BY a OPTIONS(require_partition_filter = \
             true) FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}
