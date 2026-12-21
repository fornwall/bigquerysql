use super::{ACCEPTED, assert_outcomes, assert_outcomes_against, rejected};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Span, Type};

#[test]
fn every_options_site_validates_the_name_and_the_value_type() {
    let cases = [
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(nosuchoption = 1)",
            "Unknown option: nosuchoption at [1:56]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(labels = 'x')",
            "Option labels value has type STRING which cannot be coerced to expected type \
             ARRAY<STRUCT<STRING, STRING>> at [1:65]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(require_partition_filter = \
             'x')",
            "Option require_partition_filter value has type STRING which cannot be coerced to \
             expected type BOOL at [1:83]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(partition_expiration_days = \
             'x')",
            "Option partition_expiration_days value has type STRING which cannot be coerced to \
             expected type FLOAT64 at [1:84]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(max_staleness = 1)",
            "Option max_staleness value has type INT64 which cannot be coerced to expected type \
             INTERVAL at [1:72]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(kms_key_name = 1)",
            "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
             [1:71]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(storage_uri = 1)",
            "Expected type STRING; found INT64; failed to set 'storage_uri' in OPTIONS() at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz OPTIONS(zzz_not_an_option = 1) AS SELECT \
             zzz_no_such_column",
            "Unknown option: zzz_not_an_option at [1:46]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(nosuchoption = 1))",
            "Unknown option: nosuchoption at [1:55]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(description = 1))",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:69]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 1))",
            "Option kms_key_name value has type INT64 which cannot be coerced to expected type \
             STRING at [1:70]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(zzz_not_an_option = 1))",
            "Unknown option: zzz_not_an_option at [1:84]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(kms_key_name = 1))",
            "Option kms_key_name value has type INT64 which cannot be coerced to expected type \
             STRING at [1:99]",
        ),
        (
            "CREATE TABLE tt (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(zzz_not_an_option = 1))",
            "Unknown option: zzz_not_an_option at [1:79]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(zzz_not_an_option = 1)",
            "Unknown option: zzz_not_an_option at [1:42]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:56]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(expiration_timestamp = 1)",
            "Expected type TIMESTAMP; found INT64; failed to set 'expiration_timestamp' in \
             OPTIONS() at [1:65]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(partition_expiration_days = 'x')",
            "Expected type FLOAT64; found STRING; failed to set 'partition_expiration_days' in \
             OPTIONS() at [1:70]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(nosuchoption = 1) AS SELECT 1 AS a",
            "Unknown option: nosuchoption at [1:46]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(kms_key_name = 1) AS SELECT 1 AS a",
            "Unknown option: kms_key_name at [1:46]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(privacy_policy = 1) AS SELECT 1 AS a",
            "Option privacy_policy value has type INT64 which cannot be coerced to expected type \
             STRING at [1:63]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(nosuchoption = 1)",
            "Unknown option: nosuchoption at [1:43]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(rounding_mode = 1)",
            "Unknown option: rounding_mode at [1:43]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(description = 1)",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:57]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(max_time_travel_hours = 'x')",
            "Option max_time_travel_hours value has type STRING which cannot be coerced to \
             expected type INT64 at [1:67]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(location = 1)",
            "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at [1:54]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match = 1)",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:76]",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(use_longest_match = 1) AS SELECT 1 AS a",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:66]",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(use_longest_match = 1)",
            "Option use_longest_match value has type INT64 which cannot be coerced to expected \
             type BOOL at [1:63]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(`no such option` = 1)",
            "Unknown option: `no such option` at [1:56]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = 'x')",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = NULL)",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(labels = [('k','v')])",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS()",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a NUMERIC OPTIONS(rounding_mode = \
             'ROUND_HALF_EVEN'))",
            ACCEPTED,
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(tags += [('a','b')])",
            ACCEPTED,
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(tags -= [('a','b')])",
            ACCEPTED,
        ),
    ];
    assert_outcomes(&cases);
    let unknown = cases
        .iter()
        .filter(|(_, reply)| reply.starts_with("Unknown option:"));
    for (sql, _) in unknown {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::InvalidClauseArgument),
            "for `{sql}`"
        );
    }
}

#[test]
fn an_object_type_rejects_options_declared_for_other_object_types() {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "lcc_data",
            vec![Column::new("a", Type::Int64)],
        ))
        .with_table(SimpleTable::new(
            "sweep",
            vec![Column::new("c_int64", Type::Int64)],
        ));
    let cases = [
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(kms_key_name = 1)",
            "Unknown option: kms_key_name at [1:77]",
        ),
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(require_partition_filter = 1)",
            "Unknown option: require_partition_filter at [1:77]",
        ),
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(max_staleness = 1)",
            "Unknown option: max_staleness at [1:77]",
        ),
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(partition_expiration_days = 1)",
            "Unknown option: partition_expiration_days at [1:77]",
        ),
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(file_format = 1)",
            "Unknown option: file_format at [1:77]",
        ),
        (
            "CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data \
             OPTIONS(privacy_policy = 1)",
            "Unknown option: privacy_policy at [1:77]",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz \
             OPTIONS(expiration_timestamp = 1) AS SELECT c_int64 FROM sq_scratch.sweep",
            "Option expiration_timestamp value has type INT64 which cannot be coerced to \
             expected type TIMESTAMP at [1:83]",
        ),
        (
            "CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS(kms_key_name = 1) AS \
             SELECT c_int64 FROM sq_scratch.sweep",
            "Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at \
             [1:75]",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv \
             SET OPTIONS(tags += [('a', 'b')])",
            ACCEPTED,
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv \
             SET OPTIONS(labels += [('a', 'b')])",
            "Operators '+=' and '-=' are not allowed for option labels at [1:69]",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv \
             SET OPTIONS(allow_non_incremental_definition = true)",
            "Unknown option: allow_non_incremental_definition at [1:69]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x STRING) RETURNS STRING \
             OPTIONS(data_governance_type = 'x') AS (x)",
            "'x' is not a valid value; failed to set 'data_governance_type' in function OPTIONS",
        ),
    ];
    assert_outcomes_against(&catalog, &cases);
}

#[test]
fn alter_table_constraint_changes_do_not_support_if_exists() {
    const IF_EXISTS: &str = "ALTER TABLE with constraint changes does not support IF EXISTS clause";
    for sql in [
        "ALTER TABLE IF EXISTS t DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE IF EXISTS t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c CHECK (x > 0)",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x')",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), ADD CONSTRAINT c PRIMARY KEY (x) \
         NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, SET \
         OPTIONS(description = 'x')",
        "ALTER TABLE IF EXISTS t SET OPTIONS(zzz_nope = 1), DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t ADD PRIMARY KEY (nonesuch) NOT ENFORCED",
        "ALTER TABLE IF EXISTS no_such_table DROP PRIMARY KEY IF EXISTS",
    ] {
        let error = rejected(sql);
        assert_eq!(
            error.to_string(),
            format!("{IF_EXISTS} at [1:1]"),
            "for `{sql}`"
        );
        assert_eq!(error.span(), Some(Span::new(0, sql.len())), "for `{sql}`");
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::InvalidClause),
            "for `{sql}`"
        );
    }
    assert_outcomes(&[
        (
            "  ALTER TABLE IF EXISTS t DROP PRIMARY KEY",
            format!("{IF_EXISTS} at [1:3]").as_str(),
        ),
        (
            "ALTER TABLE IF EXISTS t ALTER CONSTRAINT IF EXISTS c SET OPTIONS(description = 'y')",
            "ALTER TABLE ALTER CONSTRAINT SET OPTIONS is not supported at [1:25]",
        ),
        (
            "ALTER TABLE IF EXISTS t ADD COLUMN z INT64",
            "ALTER TABLE with schema changes does not support IF EXISTS clause at [1:1]",
        ),
    ]);
}
