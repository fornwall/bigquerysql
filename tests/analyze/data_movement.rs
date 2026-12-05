use super::{catalog, err, rejected_against, reply};
use bigquerysql::{Error, analyze};
use bigquerysql::{SimpleCatalog, catalog::SimpleModel};

fn with_a_model() -> SimpleCatalog {
    SimpleCatalog::new().with_model(SimpleModel::new(["ds", "m"]))
}

fn model_reply(sql: &str) -> String {
    rejected_against(&with_a_model(), sql).bigquery_string()
}

#[track_caller]
fn resolves(catalog: &SimpleCatalog, sql: &str) {
    analyze(sql, catalog).unwrap_or_else(|error| panic!("`{sql}` should resolve: {error:?}"));
}

const A_WILDCARD_URI: &str = "uri = 'gs://b/x-*.csv'";

#[test]
fn export_data_reads_uri_then_the_query_then_the_option_map_then_format() {
    assert_eq!(
        reply("EXPORT DATA OPTIONS(zz_not_an_option = 1) AS SELECT * FROM no_such_table"),
        "Option 'uri' is missing or empty.",
        "dry run 2026-09-16, `EXPORT DATA OPTIONS(zz_not_an_option=1) AS SELECT * FROM \
         sq_scratch.zz_no_such_table` -> `Option 'uri' is missing or empty.`: the presence of \
         `uri` is read before the source and before the option map",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, format = 'CSV', zz_not_an_option = 1) AS \
             SELECT * FROM no_such_table"
        )),
        "Table not found: no_such_table at [1:100]",
        "dry run 2026-09-16, the same shape over `sq_scratch.zz_no_such_table` -> `Not found: \
         Table bigquerytest-503519:sq_scratch.zz_no_such_table was not found in location US`: \
         the query resolves before the unknown option is reported",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, format = 'CSV', zz_not_an_option = 1) AS \
             SELECT 1 AS a"
        )),
        "Unknown option: zz_not_an_option at [1:61]",
        "dry run 2026-09-16, the same shape over `SELECT 1 AS a` -> `Unknown option: \
         zz_not_an_option at [1:63]`",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, zz_not_an_option = 1) AS SELECT 1 AS a"
        )),
        "Unknown option: zz_not_an_option at [1:45]",
        "dry run 2026-09-16, `EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', \
         zz_not_an_option=1) AS SELECT 1 AS a` -> `Unknown option: zz_not_an_option at [1:49]`: \
         the option map answers before `format` is required",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}) AS SELECT 1 AS a"
        )),
        "Option 'format' is missing or empty.",
        "dry run 2026-09-16, `EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv') AS SELECT 1 AS a` \
         -> `Option 'format' is missing or empty.`: `format` is required, not defaulted, and it \
         is the last of the four to answer",
    );
}

#[test]
fn export_data_reads_a_repeated_option_after_the_map_and_before_the_format_requirement() {
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, uri = 'gs://b/y-*.csv', zz_not_an_option = 1) \
             AS SELECT 1 AS a"
        )),
        "Unknown option: zz_not_an_option at [1:69]",
        "dry run 2026-09-16, `EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', \
         uri='gs://sq-nope/y-*.csv', zz_not_an_option=1) AS SELECT 1 AS a` -> `Unknown option: \
         zz_not_an_option at [1:77]`: the map outranks the repetition",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, uri = 'gs://b/y-*.csv') AS SELECT 1 AS a"
        )),
        "'uri' is specified more than once in EXPORT DATA OPTIONS",
        "dry run 2026-09-16, the same shape without the unknown option -> `'uri' is specified \
         more than once in EXPORT DATA OPTIONS`, where `format` is absent too, so the \
         repetition outranks the `format` requirement",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, URI = 'gs://b/y-*.csv') AS SELECT 1 AS a"
        )),
        "'uri' is specified more than once in EXPORT DATA OPTIONS",
        "dry runs 2026-09-17, `EXPORT DATA OPTIONS(uri='gs://sq-nope/x-*.csv', \
         URI='gs://sq-nope/y-*.csv', format='CSV') AS SELECT 1 AS a` and the same pair in the \
         other order both answer `'uri'`: the service folds the repeated name rather than \
         quoting the spelling that repeated it",
    );
    assert_eq!(
        reply(&format!(
            "EXPORT DATA OPTIONS({A_WILDCARD_URI}, uri = 'gs://b/y-*.csv', format = 'CSV') AS \
             SELECT * FROM no_such_table"
        )),
        "Table not found: no_such_table at [1:102]",
        "dry run 2026-09-16, the same shape over `sq_scratch.zz_no_such_table` -> `Not found: \
         Table ...`: the query still outranks the repetition",
    );
}

#[test]
fn export_data_refuses_a_connection_ahead_of_every_option_rule() {
    let refusal = err("EXPORT DATA WITH CONNECTION c OPTIONS(zz_not_an_option = 1) AS SELECT 1");
    assert_eq!(refusal.span(), None);
    assert_eq!(
        refusal.bigquery_string(),
        "EXPORT DATA doesn't support using a Connection for the current storage",
        "dry run 2026-09-16, `EXPORT DATA WITH CONNECTION `us.zz_no_such_conn` \
         OPTIONS(zz_not_an_option=1) AS SELECT 1 AS a` -> that sentence, with neither `uri` nor \
         a known option name written",
    );
}

#[test]
fn export_data_keeps_a_repeated_output_column_the_service_accepts() {
    resolves(
        &catalog(),
        &format!("EXPORT DATA OPTIONS({A_WILDCARD_URI}, format = 'CSV') AS SELECT 1 AS a, 2 AS a"),
    );
}

#[test]
fn export_model_reads_option_names_then_the_connection_then_option_values_then_the_model() {
    assert_eq!(
        model_reply("EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(zz_not_an_option = 1)"),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-16, `EXPORT MODEL sq_scratch.zz_no_such_model WITH CONNECTION \
         `us.zz_no_such_conn` OPTIONS(zz_not_an_option=1)` -> `unsupported option \
         zz_not_an_option`: the name check outranks the WITH CONNECTION refusal",
    );
    assert_eq!(
        model_reply("EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(uri = 1)"),
        "EXPORT MODEL statement does not support WITH CONNECTION clause.",
        "dry run 2026-09-16, the same shape with a declared option name -> that sentence: the \
         connection refusal outranks the option's own type check",
    );
    assert_eq!(
        model_reply("EXPORT MODEL ds.no_such_model OPTIONS(uri = 1)"),
        "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:45]",
        "dry run 2026-09-16, `EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS(uri=1)` -> the \
         same sentence at [1:54]: the option's type outranks the missing model",
    );
    assert_eq!(
        model_reply("EXPORT MODEL ds.no_such_model OPTIONS(uri = 'gs://b/m')"),
        "Model not found: ds.no_such_model at [1:14]",
        "dry run 2026-09-16, `EXPORT MODEL sq_scratch.zz_no_such_model OPTIONS(uri='gs://b/m')` \
         -> `Not found: Model bigquerytest-503519:sq_scratch.zz_no_such_model`",
    );
}

#[test]
fn export_model_requires_no_option_at_all_because_the_model_answers_first() {
    assert_eq!(
        model_reply("EXPORT MODEL ds.no_such_model"),
        "Model not found: ds.no_such_model at [1:14]",
        "dry run 2026-09-16, `EXPORT MODEL sq_scratch.zz_no_such_model` -> `Not found: Model \
         bigquerytest-503519:sq_scratch.zz_no_such_model`: the model is resolved before any \
         option is required, and no statement measured here requires `uri` at all",
    );
    resolves(&with_a_model(), "EXPORT MODEL ds.m");
    resolves(
        &with_a_model(),
        "EXPORT MODEL ds.m OPTIONS(uri = 'gs://b/m')",
    );
}

#[test]
fn export_table_metadata_refuses_a_connection_first_and_then_the_table_it_found() {
    let connection = err("EXPORT TABLE METADATA FROM no_such_table WITH CONNECTION c");
    assert_eq!(connection.span(), None);
    assert_eq!(
        connection.bigquery_string(),
        "EXPORT METADATA statement does not support WITH CONNECTION clause.",
        "dry run 2026-09-16, `EXPORT TABLE METADATA FROM sq_scratch.zz_no_such_table WITH \
         CONNECTION `us.zz_no_such_conn`` -> that sentence, which says EXPORT METADATA where the \
         statement is written EXPORT TABLE METADATA, and which outranks the missing table",
    );
    assert_eq!(
        reply("EXPORT TABLE METADATA FROM no_such_table"),
        "Table not found: no_such_table at [1:28]",
        "dry run 2026-09-16, `EXPORT TABLE METADATA FROM sq_scratch.zz_no_such_table \
         OPTIONS(zz_not_an_option=1)` -> `Not found: Table ...`: the table outranks the options",
    );
    let iceberg = err("EXPORT TABLE METADATA FROM KeyValue OPTIONS(zz_not_an_option = 1)");
    assert_eq!(iceberg.span(), None);
    assert_eq!(
        iceberg.bigquery_string(),
        "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg",
        "dry runs 2026-09-16: `EXPORT TABLE METADATA FROM sq_scratch.sweep` and the same with \
         `OPTIONS(zz_not_an_option=1)` both answer that sentence, so the Iceberg check precedes \
         the option map. Smallquery stores no Apache Iceberg table, so every table it can resolve \
         answers it and EXPORT TABLE METADATA reaches no resolved tree",
    );
}

#[test]
fn load_data_answers_its_from_files_options_before_the_destination() {
    assert_eq!(
        reply("LOAD DATA INTO no_such_ds.t FROM FILES(format = 'CSV', zz_not_an_option = 1)"),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-16, `LOAD DATA INTO zz_no_such_ds.t FROM \
         FILES(uris=['gs://cloud-samples-data/bigquery/us-states/us-states.csv'], format='CSV', \
         zz_not_an_option=1)` -> `unsupported option zz_not_an_option`, where the same statement \
         with a known option list answers `Not found: Dataset \
         bigquerytest-503519:zz_no_such_ds was not found in location US`",
    );
    assert_eq!(
        reply("LOAD DATA INTO no_such_ds.t FROM FILES(uris = 'gs://b/x.csv', format = 'CSV')"),
        "Expected type ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at [1:47]",
        "dry run 2026-09-16, `LOAD DATA INTO zz_no_such_ds.t FROM FILES(uris='gs://x', \
         format='CSV')` -> the same sentence at [1:48]: the value check of the FROM FILES list \
         outranks the destination too",
    );
}

#[test]
fn the_two_load_data_option_lists_are_read_by_different_checkers_in_a_measured_order() {
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(format = 'CSV', \
             zz_also_not = 1)"
        ),
        "unsupported option zz_also_not",
        "dry run 2026-09-16, the same shape over `sq_scratch.zz_load_target` -> `unsupported \
         option zz_also_not`: the FROM FILES list is read first, and without a position",
    );
    assert_eq!(
        reply("LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(format = 'CSV')"),
        "required option uris missing",
        "dry run 2026-09-16, `LOAD DATA INTO sq_scratch.zz_load_target \
         OPTIONS(zz_not_an_option=1) FROM FILES(format='CSV')` -> `required option uris \
         missing`: the missing `uris` outranks the table-level option map",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')"
        ),
        "Unknown option: zz_not_an_option at [1:29]",
        "dry run 2026-09-16, `LOAD DATA INTO sq_scratch.zz_load_target \
         OPTIONS(zz_not_an_option=1) FROM FILES(uris=[...], format='CSV')` -> `Unknown option: \
         zz_not_an_option at [1:50]`: the table-level list carries a position where the FROM \
         FILES list carries none",
    );
}

#[test]
fn the_two_load_data_option_lists_admit_different_names() {
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(field_delimiter = ',') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')"
        ),
        "Unsupported option 'field_delimiter' in table OPTIONS",
        "dry runs 2026-09-16: `field_delimiter` is admitted inside FROM FILES -- \
         `field_delimiter=1` there answers `Expected type STRING; found INT64; failed to set \
         'field_delimiter' in OPTIONS() at [1:150]` -- and `description`, refused by FROM FILES \
         with `unsupported option description`, is admitted by the table-level list. Dry run \
         2026-10-21 over `sq_scratch.zz_load_target`: the table-level list refuses \
         `field_delimiter` with this sentence, without a position",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             description = 'x')"
        ),
        "unsupported option description",
    );
}

#[test]
fn a_load_data_option_type_mismatch_is_worded_per_list() {
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV', \
             skip_leading_rows = 'x')"
        ),
        "Expected type INT64; found STRING; failed to set 'skip_leading_rows' in OPTIONS() \
         at [1:93]",
        "dry run 2026-09-16, the same option in the same list -> the same sentence at [1:152]",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(description = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')"
        ),
        "Option description value has type INT64 which cannot be coerced to expected type STRING \
         at [1:43]",
        "dry run 2026-09-16, `LOAD DATA INTO sq_scratch.zz_load_target OPTIONS(description=1) \
         FROM FILES(...)` -> the same sentence at [1:62]: the table-level list speaks the \
         coercion dialect and the FROM FILES list the failed-to-set one",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(kms_key_name = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')"
        ),
        "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at [1:44]",
        "dry run 2026-09-16, the same shape -> the same sentence at [1:63]: the four table \
         options that fail to set at CREATE TABLE do so here too",
    );
}

#[test]
fn the_load_data_table_option_list_types_uris_and_format_beside_every_table_option() {
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(uris = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')"
        ),
        "Option uris value has type INT64 which cannot be coerced to expected type ARRAY<STRING> \
         at [1:36]",
        "dry run 2026-09-16, `LOAD DATA INTO sq_scratch.zz_load_target OPTIONS(uris=1) FROM \
         FILES(...)` -> the same sentence at [1:55], where `CREATE TABLE ... OPTIONS(uris = 1)` \
         answers `Unknown option: uris`",
    );
    assert_eq!(
        reply("CREATE TABLE ds.t (a INT64) OPTIONS(uris = 1)"),
        "Unknown option: uris at [1:37]",
    );
}

#[test]
fn load_data_refuses_a_temp_table_after_reading_the_from_files_option_names() {
    assert_eq!(
        reply("LOAD DATA INTO TEMP TABLE t FROM FILES(format = 'CSV', zz_not_an_option = 1)"),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-16, `LOAD DATA INTO TEMP TABLE zz_temp_probe FROM FILES(format='CSV', \
         zz_not_an_option=1)` -> `unsupported option zz_not_an_option`",
    );
    let temp = err(
        "LOAD DATA INTO TEMP TABLE t FROM FILES(uris = ['gs://b/x.csv'], \
                    format = 'CSV')",
    );
    assert_eq!(temp.span(), None);
    assert_eq!(
        temp.bigquery_string(),
        "Use of LOAD DATA statement with TEMP TABLE requires a script or session",
        "cached dry run, `LOAD DATA INTO TEMP TABLE load_temp_probe FROM FILES(format='CSV', \
         uris=['gs://bucket/f.csv'])` -> that sentence, recorded in \
         `bigquerysql-compliance`'s `LoadDataTempTable` row",
    );
}

#[test]
fn load_data_resolves_a_column_list_and_a_partitioning_clause() {
    let catalog = catalog();
    resolves(
        &catalog,
        "LOAD DATA INTO ds.t (name STRING, post_abbr STRING) FROM FILES(uris = ['gs://b/x.csv'], \
         format = 'CSV')",
    );
    resolves(
        &catalog,
        "LOAD DATA OVERWRITE ds.t (a STRING) PARTITION BY DATE(_PARTITIONTIME) FROM FILES(uris = \
         ['gs://b/x.csv'], format = 'CSV')",
    );
    resolves(
        &catalog,
        "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
    );
}

#[test]
fn the_clauses_of_load_data_this_fork_does_not_model_stop_at_the_frontier() {
    for sql in [
        "LOAD DATA INTO ds.t PARTITIONS(x = 1) FROM FILES(uris = ['gs://b/x.csv'])",
        "LOAD DATA INTO ds.t OVERWRITE PARTITIONS(x = 1) FROM FILES(uris = ['gs://b/x.csv'])",
        "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv']) WITH PARTITION COLUMNS (p INT64)",
    ] {
        assert!(
            matches!(err(sql), Error::Unsupported { .. }),
            "{sql} should stop at the frontier",
        );
    }
}

#[test]
fn the_destination_of_a_load_data_is_read_by_the_engine_after_every_rule_here() {
    assert_eq!(
        reply(
            "LOAD DATA INTO no_such_ds.t OPTIONS(zz_not_an_option = 1) FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV')"
        ),
        "Unknown option: zz_not_an_option at [1:37]",
        "a measured divergence of order. Dry run 2026-09-16, `LOAD DATA INTO zz_no_such_ds.t \
         OPTIONS(zz_not_an_option=1) FROM FILES(uris=[...], format='CSV')` -> `Not found: \
         Dataset bigquerytest-503519:zz_no_such_ds was not found in location US`. The service \
         reads the destination between the FROM FILES list and every rule that follows it; this \
         fork has no catalog answer for a write target in the front end, so \
         `smallquery-engine` reads the name, its dataset and its type once the whole front end \
         has run, and `db::mod` pins those three refusals. Only which of two rejections wins \
         moves",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO no_such_ds.t OPTIONS(field_delimiter = ',') {A_CSV_FILE}"
        )),
        "Unsupported option 'field_delimiter' in table OPTIONS",
        "the same divergence. Dry run 2026-10-21, `LOAD DATA INTO zz_no_such_ds_q.zz_load_target \
         OPTIONS (field_delimiter = ',') FROM FILES (...)` -> `Not found: Dataset \
         bigquerytest-503519:zz_no_such_ds_q was not found in location US`",
    );
    assert_eq!(
        reply("LOAD DATA INTO no_such_ds.t FROM FILES(format = 'CSV')"),
        "required option uris missing",
        "the same divergence read from the other side. Dry run 2026-09-16, `LOAD DATA INTO \
         zz_no_such_ds.t FROM FILES(format='CSV')` -> that same dataset sentence",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO no_such_ds.t (a INT64) PARTITION BY a {A_CSV_FILE}"
        )),
        reply(&format!(
            "LOAD DATA INTO ds.t (a INT64) PARTITION BY a {A_CSV_FILE}"
        )),
        "dry run 2026-09-17, `LOAD DATA INTO zz_no_such_ds.t (a INT64) PARTITION BY a FROM \
         FILES(...)` -> the dataset sentence, and the same statement over \
         `sq_scratch.lcc_view` -> `bigquerytest-503519:sq_scratch.lcc_view is not allowed for \
         this operation because it currently has type VIEW.`, so the destination outranks every \
         schema rule the front end answers here. The two schema rules this port reaches first \
         are the same one",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO no_such_ds.t OPTIONS(table_format = 'ICEBERG') {A_CSV_FILE}"
        )),
        "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.",
        "dry run 2026-09-17, `LOAD DATA INTO zz_no_such_ds.t OPTIONS(table_format='ICEBERG') \
         FROM FILES(...)` -> the Iceberg sentence, so that one refusal really does outrank the \
         destination and this port agrees with the service about it",
    );
    resolves(
        &catalog(),
        "LOAD DATA INTO no_such_ds.t FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')",
    );
}

#[track_caller]
fn resolves_though_the_service_refuses(sql: &str, sentence: &str, evidence: &str) {
    assert!(
        analyze(sql, &catalog()).is_ok(),
        "`{sql}` resolves here, where the service answers `{sentence}`: {evidence}",
    );
}

#[test]
fn the_value_domain_rules_this_run_did_not_port_are_recorded_with_the_service_sentence() {
    resolves_though_the_service_refuses(
        &format!("EXPORT DATA OPTIONS({A_WILDCARD_URI}, format = 'NOT_A_FORMAT') AS SELECT 1 AS a"),
        "'NOT_A_FORMAT' is not a valid value; failed to set 'format' in EXPORT DATA OPTIONS",
        "dry run 2026-09-16. `compression = 'NOT_A_CODEC'` answers the same sentence for its own          name, so the rule covers a set of EXPORT DATA options whose accepted values no measured          statement enumerates",
    );
    for (option, format) in [
        ("enable_list_inference = true", "CSV"),
        ("enum_as_string = false", "CSV"),
        ("field_delimiter = ','", "PARQUET"),
    ] {
        let name = option.split(' ').next().unwrap();
        resolves_though_the_service_refuses(
            &format!(
                "LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x.csv'], format = '{format}', \
                 {option})"
            ),
            &format!("{name} option not valid for format {format}."),
            "dry runs 2026-10-21. A FROM FILES option a format does not take is refused for \
             any value but NULL; enable_list_inference and enum_as_string are taken by PARQUET \
             alone of CSV, JSON, AVRO, PARQUET, ORC, GOOGLE_SHEETS and DATASTORE_BACKUP, and \
             enable_logical_types, json_extension, projection_fields, skip_leading_rows and \
             sheet_range are refused the same way. Which option answers when two are refused \
             is a fixed order rather than the written one, and which format takes which \
             option is unmeasured for the other names, so the rule is not closed over its \
             input domain",
        );
    }
    resolves_though_the_service_refuses(
        "EXPORT DATA OPTIONS(uri = 'gs://b/x.csv', format = 'CSV') AS SELECT 1 AS a",
        "Invalid uri specification. Option 'uri' value must be a wild card URI.",
        "cached dry run. The shape a wild-card URI must have is not measured beyond the one          rejected spelling, so the rule is not closed over its input domain",
    );
}

const A_CSV_FILE: &str = "FROM FILES(uris = ['gs://b/x.csv'], format = 'CSV')";

#[test]
fn load_data_refuses_the_three_iceberg_table_options_by_name_after_the_from_files_list() {
    for written in [
        "table_format = 'ICEBERG'",
        "file_format = 'PARQUET'",
        "storage_uri = 'gs://b/x'",
    ] {
        assert_eq!(
            reply(&format!(
                "LOAD DATA INTO ds.t OPTIONS({written}) {A_CSV_FILE}"
            )),
            "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.",
            "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_load_target OPTIONS({written}) \
             FROM FILES(uris=[...], format='CSV')` -> that sentence. The name is what is read, \
             not the value",
        );
    }
    assert_eq!(
        reply("LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(format = 'CSV')"),
        "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.",
        "dry run 2026-09-17, the same statement over `FROM FILES(format='CSV')` -> the Iceberg \
         sentence rather than `required option uris missing`",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
             ['gs://b/x.csv'], format = 'CSV', zz_not_an_option = 1)"
        ),
        "unsupported option zz_not_an_option",
        "dry run 2026-09-17: the FROM FILES name check still outranks the Iceberg refusal",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(table_format = 'ICEBERG') FROM FILES(uris = \
             'gs://b/x.csv', format = 'CSV')"
        ),
        "Expected type ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at [1:73]",
        "dry run 2026-09-17, the same shape over `sq_scratch.zz_load_target` -> `Expected type \
         ARRAY<STRING>; found STRING; failed to set 'uris' in OPTIONS() at [1:90]`: the FROM \
         FILES value check outranks the Iceberg refusal too",
    );
    assert_eq!(
        reply(
            "LOAD DATA INTO ds.t OPTIONS(table_format = 1) FROM FILES(uris = ['gs://b/x.csv'], \
             format = 'CSV')"
        ),
        "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.",
        "the name alone decides, so the LOAD DATA table list keeps `table_format` as a declared \
         option only for the sake of a statement that never reaches its type check here",
    );
    resolves(
        &catalog(),
        &format!("LOAD DATA INTO ds.t OPTIONS(max_staleness = INTERVAL 1 HOUR) {A_CSV_FILE}"),
    );
}

#[test]
fn load_data_reads_the_partition_by_and_cluster_by_rules_of_a_schema_creation() {
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a INT64) PARTITION BY a {A_CSV_FILE}"
        )),
        "PARTITION BY expression must be _PARTITIONDATE, DATE(_PARTITIONTIME), \
         DATE(<timestamp_column>), DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, \
         DAY/HOUR/MONTH/YEAR), a DATE column, TIMESTAMP_TRUNC(<timestamp_column>, \
         DAY/HOUR/MONTH/YEAR), DATE_TRUNC(<date_column>, MONTH/YEAR), or \
         RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, <int64_value>[, \
         <int64_value>]))",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev3_a (a INT64) PARTITION BY a FROM \
         FILES(uris=[...], format='CSV')`: LOAD DATA answers the schema spelling of the rule, \
         not the query one",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(a, MINUTE) \
             {A_CSV_FILE}"
        )),
        reply("CREATE TABLE ds.u (a TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(a, MINUTE)"),
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev3_b (a TIMESTAMP) PARTITION BY \
         TIMESTAMP_TRUNC(a, MINUTE) FROM FILES(...)` answers the same schema sentence CREATE \
         TABLE does",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a DATE, b DATE) PARTITION BY a, b {A_CSV_FILE}"
        )),
        "Only a single PARTITION BY expression is supported but found 2",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_c (a DATE, b DATE) PARTITION BY \
         a, b FROM FILES(...)`",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a INT64, b INT64, c INT64, d INT64, e INT64) CLUSTER BY a, b, \
             c, d, e {A_CSV_FILE}"
        )),
        "5 clustering fields specified, exceeding the limit of 4.",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_b (...) CLUSTER BY a, b, c, d, \
         e FROM FILES(...)`: LOAD DATA shares the field-count rule with CREATE TABLE",
    );
}

#[test]
fn load_data_repeats_a_clustering_column_in_the_query_spelling_and_ahead_of_the_field_count() {
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a INT64, b INT64) CLUSTER BY a, b, a {A_CSV_FILE}"
        )),
        "Same column cannot be used multiple times as clustering column: 'a'",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_a (a INT64, b INT64) CLUSTER BY \
         a, b, a FROM FILES(...)`",
    );
    assert_eq!(
        reply("CREATE TABLE ds.u (a INT64, b INT64) CLUSTER BY a, b, a"),
        "Same column cannot be used multiple times as clustering column: 'a'",
        "dry run 2026-09-17, `CREATE TABLE sq_scratch.zz_rev4_ct2 (a INT64, b INT64) CLUSTER BY \
         a, b, a` answered `Field can only appear once in clustering fields. Invalid field: a.`; \
         the port words a schema creation's repeat the LOAD DATA way",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a INT64) CLUSTER BY a, a, a, a, a {A_CSV_FILE}"
        )),
        "Same column cannot be used multiple times as clustering column: 'a'",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev3_c (a INT64) CLUSTER BY a, a, a, \
         a, a FROM FILES(...)`: the repetition outranks the field count for LOAD DATA",
    );
    assert_eq!(
        reply("CREATE TABLE ds.u (a INT64) CLUSTER BY a, a, a, a, a"),
        "Same column cannot be used multiple times as clustering column: 'a'",
        "dry run 2026-09-17, `CREATE TABLE sq_scratch.zz_rev4_ct1 (a INT64) CLUSTER BY a, a, a, \
         a, a` answered `5 clustering fields specified, exceeding the limit of 4.`: for a schema \
         creation the service ranks the field count first; the port answers the repetition \
         first for every creation",
    );
}

#[test]
fn load_data_reads_a_clustering_columns_collation_and_its_composite_type() {
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a STRING COLLATE 'und:ci') CLUSTER BY a {A_CSV_FILE}"
        )),
        "Fields specified for clustering cannot have collation. Invalid field: a.",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_y (a STRING COLLATE 'und:ci') \
         CLUSTER BY a FROM FILES(...)`",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a ARRAY<INT64>) CLUSTER BY a {A_CSV_FILE}"
        )),
        "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_ab (a ARRAY<INT64>) CLUSTER BY \
         a FROM FILES(...)`",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a INTERVAL) CLUSTER BY a {A_CSV_FILE}"
        )),
        "Use of INTERVAL type as a CLUSTER BY column is not supported",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_ac (a INTERVAL) CLUSTER BY a \
         FROM FILES(...)`",
    );
}

#[test]
fn load_data_clusters_by_a_time_column_where_its_create_table_twin_refuses_one() {
    resolves(
        &catalog(),
        &format!("LOAD DATA INTO ds.t (a TIME) CLUSTER BY a {A_CSV_FILE}"),
    );
    assert_eq!(
        reply("CREATE TABLE ds.u (a TIME) CLUSTER BY a"),
        "Field a has type TIME, which is not supported for clustering.",
        "dry runs 2026-09-17: `CREATE TABLE sq_scratch.zz_rev4_ct8 (a TIME) CLUSTER BY a` and \
         `CREATE TABLE sq_scratch.zz_rev4_ct7 (a BYTES) CLUSTER BY a` answer that sentence, \
         while `LOAD DATA INTO sq_scratch.zz_rev4_aa (a TIME) CLUSTER BY a FROM FILES(...)` is \
         accepted outright, so the unsupported-type rule is a schema-creation rule and LOAD \
         DATA is held out of it",
    );
}

#[test]
fn load_data_reads_a_columns_annotations_where_it_does_not_read_a_table_level_collate() {
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a STRING COLLATE 'xx') {A_CSV_FILE}"
        )),
        "Collation 'xx' is unsupported.",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev3_d (a STRING COLLATE 'xx') FROM \
         FILES(...)`",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a STRUCT<b STRING COLLATE 'xx'>) {A_CSV_FILE}"
        )),
        "Collation 'xx' is unsupported.",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_ag (a STRUCT<b STRING COLLATE \
         'xx'>) FROM FILES(...)`",
    );
    assert_eq!(
        reply(&format!(
            "LOAD DATA INTO ds.t (a ARRAY<INT64> NOT NULL) {A_CSV_FILE}"
        )),
        "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
         empty array.",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_ad (a ARRAY<INT64> NOT NULL) \
         FROM FILES(...)`",
    );
    assert_eq!(
        reply(&format!("LOAD DATA INTO ds.t (a STRING(MAX)) {A_CSV_FILE}")),
        "Field 'a' has unsupported type parameter MAX",
        "dry run 2026-09-17, `LOAD DATA INTO sq_scratch.zz_rev4_ae (a STRING(MAX)) FROM \
         FILES(...)`",
    );
    resolves(
        &catalog(),
        &format!("LOAD DATA INTO ds.t (a INT64) COLLATE 'xx' {A_CSV_FILE}"),
    );
}

#[test]
fn load_data_reads_a_partition_only_table_option() {
    for name in [
        "require_partition_filter = true",
        "partition_expiration_days = 1",
    ] {
        let refused = name
            .split(' ')
            .next()
            .expect("each option is written as a pair");
        assert_eq!(
            reply(&format!(
                "LOAD DATA INTO ds.t (a INT64) OPTIONS({name}) {A_CSV_FILE}"
            )),
            format!(
                "{refused} value in table OPTIONS is only supported for a CREATE TABLE \
                 statement with a PARTITION BY clause"
            ),
            "dry runs 2026-09-17 and 2026-09-16 over `sq_scratch.zz_load_target`: LOAD DATA \
             answers the CREATE TABLE sentence verbatim, naming CREATE TABLE",
        );
    }
    resolves(
        &catalog(),
        &format!(
            "LOAD DATA INTO ds.t (a DATE) PARTITION BY a OPTIONS(require_partition_filter = \
             true) {A_CSV_FILE}"
        ),
    );
}

#[test]
fn export_data_reads_its_uri_with_the_request_evaluator_before_everything_else() {
    const X: &str = "'gs://zq-bucket/x/*.csv'";
    for (sql, answered) in [
        (
            "EXPORT DATA OPTIONS(uri = CONCAT('gs://zq-bucket/', LPAD('a', 3), '/*.csv'), \
                 format = 'CSV') AS SELECT missing_name"
                .to_owned(),
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = 1, format = 'CSV') AS SELECT missing_name".to_owned(),
            "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:27]",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(uri = IF(ARRAY_INCLUDES([1], 1), {X}, {X}), format = 'CSV') \
                 AS SELECT 1 AS x"
            ),
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'uri' in OPTIONS()",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(uri = IF(ARRAY_FIRST([1]) IS NULL, {X}, {X}), format = \
                 'CSV') AS SELECT 1 AS x"
            ),
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'uri' in OPTIONS()",
        ),
        (
            "EXPORT DATA OPTIONS(uri = CONCAT('gs://zq-bucket/', CAST(ML.LP_NORM([1]) AS STRING), \
             '/*.csv'), format = 'CSV') AS SELECT 1 AS x"
                .to_owned(),
            "Function not found: ML.LP_NORM; failed to set 'uri' in OPTIONS() at [1:58]",
        ),
        (
            "EXPORT DATA OPTIONS(uri = foo, format = 'CSV') AS SELECT 1 AS x".to_owned(),
            "Unrecognized name: foo; failed to set 'uri' in OPTIONS() at [1:27]",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(uri = GREATEST(COLLATE({X}, 'und:ci'), 'a'), format = 'CSV') \
                 AS SELECT 1 AS x"
            ),
            "Collation is not supported for function: greatest; failed to set 'uri' in OPTIONS()",
        ),
        (
            format!(
                "EXPORT DATA WITH CONNECTION `us.zq_conn` OPTIONS(uri = LPAD({X}, 3), format = \
                 'CSV') AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(field_delimiter = CAST(RAND() AS STRING), uri = LPAD({X}, 3), \
                 format = 'CSV') AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(uri = {X}, uri = LPAD('gs://zq-bucket/y/*.csv', 3), format = \
                 'CSV') AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'LPAD'; failed to set 'uri' in OPTIONS()",
        ),
    ] {
        assert_eq!(
            reply(&sql),
            answered,
            "dry run 2026-10-21 against bigquerytest-503519: `{sql}` -> `{answered}`",
        );
    }
}

#[test]
fn export_data_reads_every_option_with_the_ddl_evaluator_after_the_query() {
    const X: &str = "uri = 'gs://zq-bucket/x/*.csv'";
    for (sql, answered) in [
        (
            format!("EXPORT DATA OPTIONS({X}, format = LPAD('CSV', 3)) AS SELECT missing_name"),
            "Unrecognized name: missing_name at [1:88]",
        ),
        (
            format!("EXPORT DATA OPTIONS({X}, format = LPAD('CSV', 3)) AS SELECT 1 AS x"),
            "Found unsupported function call 'LPAD'; failed to evaluate 'format' in EXPORT DATA \
             OPTIONS",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = LPAD(',', 1)) AS \
                 SELECT IF(ARRAY_INCLUDES([1], 1), 'a', 'b') AS x"
            ),
            "Function ARRAY_INCLUDES is not yet implemented.",
        ),
        (
            "EXPORT DATA OPTIONS(uri = IF(CEILING(1.5) = 2, 'gs://zq-bucket/x/*.csv', \
                 'gs://zq-bucket/y/*.csv'), format = 'CSV') AS SELECT 1 AS x"
                .to_owned(),
            "Unsupported built-in function: ceiling; failed to evaluate 'uri' in EXPORT DATA \
             OPTIONS",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS({X}, field_delimiter = LPAD(',', 1), uri = \
                 'gs://zq-bucket/y/*.csv', format = 'CSV') AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'LPAD'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            format!("EXPORT DATA OPTIONS({X}, field_delimiter = LPAD(',', 1)) AS SELECT 1 AS x"),
            "Found unsupported function call 'LPAD'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = CAST(RAND() AS \
                 STRING), header = (LPAD('a', 1) = 'a')) AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'RAND'; failed to evaluate 'field_delimiter' in \
             EXPORT DATA OPTIONS",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS({X}, format = 'CSV', header = (LPAD('a', 1) = 'a'), \
                 field_delimiter = CAST(RAND() AS STRING)) AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'LPAD'; failed to evaluate 'header' in EXPORT DATA \
             OPTIONS",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = \
                 CAST(ML.LP_NORM([1]) AS STRING)) AS SELECT 1 AS x"
            ),
            "Found unsupported function call 'BIGQUERYGOOGLESQL:ML.LP_NORM'; failed to evaluate \
             'field_delimiter' in EXPORT DATA OPTIONS",
        ),
    ] {
        assert_eq!(
            reply(&sql),
            answered,
            "dry run 2026-10-21 against bigquerytest-503519: `{sql}` -> `{answered}`",
        );
    }
    for sql in [
        format!(
            "EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = IF(ARRAY_FIRST([1]) IS \
             NULL, ',', ';')) AS SELECT 1 AS x"
        ),
        format!(
            "EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = IF(ARRAY_INCLUDES([1], \
             1), ',', ';')) AS SELECT 1 AS x"
        ),
        "EXPORT DATA OPTIONS(uri = IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), \
             'gs://zq-bucket/x/*.csv', 'gs://zq-bucket/y/*.csv'), format = 'CSV') AS SELECT 1 \
             AS x"
            .to_owned(),
        format!("EXPORT DATA OPTIONS({X}, format = 'CSV', field_delimiter = foo) AS SELECT 1 AS x"),
    ] {
        analyze(&sql, &catalog()).unwrap_or_else(|error| {
            panic!("dry run 2026-10-21 against bigquerytest-503519 accepts `{sql}`: {error:?}")
        });
    }
}

#[test]
fn load_data_reads_its_from_files_options_with_the_request_evaluator_in_written_order() {
    const FILES: &str = "uris = ['gs://zq-bucket/o.csv']";
    for (sql, answered) in [
        (
            format!("LOAD DATA INTO ds.t FROM FILES ({FILES}, format = LPAD('CSV', 3))"),
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t FROM FILES ({FILES}, format = IF(ARRAY_INCLUDES([1], 1), \
                 'CSV', 'JSON'))"
            ),
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'format' in OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = [IF(ARRAY_INCLUDES([1], 1), \
             'gs://zq-bucket/o.csv', 'gs://zq-bucket/p.csv')], format = 'CSV')"
                .to_owned(),
            "Found unsupported function call 'ARRAY[...]'; failed to set 'uris' in OPTIONS()",
        ),
        (
            format!("LOAD DATA INTO ds.t FROM FILES ({FILES}, format = foo)"),
            "Unrecognized name: foo; failed to set 'format' in OPTIONS() at [1:75]",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t FROM FILES ({FILES}, format = CAST(ML.LP_NORM([1]) AS \
                 STRING))"
            ),
            "Function not found: ML.LP_NORM; failed to set 'format' in OPTIONS() at [1:80]",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t FROM FILES ({FILES}, format = 'CSV', field_delimiter = \
                 CAST(RAND() AS STRING), skip_leading_rows = LENGTH(LPAD('a', 1)))"
            ),
            "Found unsupported function call 'RAND'; failed to set 'field_delimiter' in OPTIONS()",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t FROM FILES ({FILES}, format = 'CSV', skip_leading_rows = \
                 LENGTH(LPAD('a', 1)), field_delimiter = CAST(RAND() AS STRING))"
            ),
            "Found unsupported function call 'LPAD'; failed to set 'skip_leading_rows' in \
             OPTIONS()",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (format = LPAD('CSV', 3))".to_owned(),
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t (a INT64, a STRING) FROM FILES ({FILES}, format = \
                 LPAD('CSV', 3))"
            ),
            "Found unsupported function call 'LPAD'; failed to set 'format' in OPTIONS()",
        ),
        (
            format!(
                "LOAD DATA INTO ds.t FROM FILES ({FILES}, format = LPAD('CSV', 3), zz_nope = 1)"
            ),
            "unsupported option zz_nope",
        ),
    ] {
        assert_eq!(
            reply(&sql),
            answered,
            "dry run 2026-10-21 against bigquerytest-503519 with sq_scratch.chf_base and \
             sq_scratch.zq_load_new for ds.t: `{sql}` -> `{answered}`",
        );
    }
}
