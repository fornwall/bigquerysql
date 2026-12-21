use super::{
    ACCEPTED, assert_bigquery_restrictions, assert_outcomes, assert_outcomes_against,
    assert_resolves, rejected,
};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, Column, SimpleCatalog, SimpleTable, Span, Type};

const SET_OPTIONS_FIRST: &str = "ALTER TABLE does not support mixing SET OPTIONS and {ADD | \
                                 DROP} {CONSTRAINT | PRIMARY KEY} actions";
const CONSTRAINT_FIRST: &str = "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT | \
                                PRIMARY KEY} and SET OPTIONS actions";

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
fn parentheses_make_a_bare_option_name_an_expression() {
    // Unparenthesized, a one-name path is stored as a string.
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description = nosuchname)",
            ACCEPTED,
        ),
        (
            "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = foo)",
            ACCEPTED,
        ),
        (
            "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = (foo))",
            "Unrecognized name: foo at [1:57]",
        ),
    ]);
}

#[test]
fn an_option_value_refuses_aggregate_and_analytic_calls() {
    assert_outcomes(&[
        (
            "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = CAST(COUNT(*) AS STRING))",
            "Aggregate function COUNT(*) not allowed in option at [1:61]",
        ),
        (
            "ALTER TABLE sq_scratch.pk_t SET OPTIONS (description = \
             CAST(ROW_NUMBER() OVER () AS STRING))",
            "Analytic function not allowed in option at [1:61]",
        ),
    ]);
}

#[test]
fn options_bigquery_refuses_outright_are_bigquery_restrictions() {
    assert_bigquery_restrictions(&[
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY(a) NOT ENFORCED OPTIONS(description = 'x'))",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x'))",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS(description = 'x')",
            "Primary key options are not supported",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x')",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED OPTIONS(description \
             = 'x')",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS(use_longest_match = true)",
            "Primary key options are not supported",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS(description = 'x', \
             description = 'y')",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "ALTER TABLE t SET OPTIONS(asynchronous = true)",
            "Unsupported option 'asynchronous' in table OPTIONS",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(use_longest_match = true) AS SELECT 1 AS a",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(failover_reservation = 'x')",
            "CREATE SCHEMA does not support the option: failover_reservation",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(primary_replica = 'x')",
            "CREATE SCHEMA does not support the option: primary_replica",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(replica_kms_key = 'x')",
            "CREATE SCHEMA does not support the option: replica_kms_key",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x'))",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 OPTIONS(kms_key_name = 'x')>)",
            "Unsupported option 'kms_key_name' in OPTIONS for field a.b",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(asynchronous = true))",
            "asynchronous option is only supported for generated columns.",
        ),
        // The table and schema sentences echo the written case; CREATE SCHEMA's lowers it.
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(USE_LONGEST_MATCH = true)",
            "Unsupported option 'USE_LONGEST_MATCH' in table OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(USE_LONGEST_MATCH = true)",
            "Unsupported option 'USE_LONGEST_MATCH' in schema OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(FAILOVER_RESERVATION = 'x')",
            "CREATE SCHEMA does not support the option: failover_reservation",
        ),
    ]);
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, PRIMARY KEY(a) NOT ENFORCED OPTIONS())",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS()",
    ]);
    assert_outcomes(&[(
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(zzz_nope = 1))",
        "Unknown option: zzz_nope at [1:84]",
    )]);
}

#[test]
fn alter_table_may_not_mix_set_options_with_a_constraint_action() {
    // The sentence names the two kinds in the order the first of each is written.
    #[rustfmt::skip]
    assert_outcomes(&[
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), DROP PRIMARY KEY IF EXISTS",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), DROP CONSTRAINT IF EXISTS c",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP CONSTRAINT IF EXISTS c, SET OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD PRIMARY KEY (x) NOT ENFORCED",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, SET OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD CONSTRAINT c PRIMARY KEY (x) NOT \
             ENFORCED",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD CONSTRAINT c FOREIGN KEY (x) \
             REFERENCES t(x) NOT ENFORCED",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, SET \
             OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD FOREIGN KEY (x) REFERENCES t(x) \
             NOT ENFORCED",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, SET \
             OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, SET OPTIONS(description \
             = 'x')",
            CONSTRAINT_FIRST,
        ),
        ("ALTER TABLE t SET OPTIONS(), DROP PRIMARY KEY IF EXISTS", SET_OPTIONS_FIRST),
        ("ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS()", CONSTRAINT_FIRST),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), DROP PRIMARY KEY IF EXISTS, DROP \
             CONSTRAINT IF EXISTS c",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x'), DROP \
             CONSTRAINT IF EXISTS c",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, DROP CONSTRAINT IF EXISTS c, SET \
             OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), SET OPTIONS(friendly_name = 'y'), DROP \
             PRIMARY KEY IF EXISTS",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x'), SET \
             OPTIONS(friendly_name = 'y')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), DROP PRIMARY KEY IF EXISTS, DROP \
             CONSTRAINT IF EXISTS c, SET OPTIONS(friendly_name = 'y')",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x'), DROP \
             CONSTRAINT IF EXISTS c, SET OPTIONS(friendly_name = 'y')",
            CONSTRAINT_FIRST,
        ),
        // The mix outranks the options' own refusals.
        (
            "ALTER TABLE t SET OPTIONS(description = 'x', description = 'y'), DROP PRIMARY KEY IF \
             EXISTS",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x', description \
             = 'y')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(use_longest_match = true), DROP PRIMARY KEY IF EXISTS",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(use_longest_match = true)",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD PRIMARY KEY (x) NOT ENFORCED \
             OPTIONS(description = 'y')",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS(description = 'y'), SET \
             OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD CONSTRAINT c FOREIGN KEY (x) \
             REFERENCES t(x) NOT ENFORCED OPTIONS(description = 'y')",
            SET_OPTIONS_FIRST,
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'y'), SET OPTIONS(description = 'x')",
            CONSTRAINT_FIRST,
        ),
        // A positioned refusal outranks the mix.
        (
            "ALTER TABLE t SET OPTIONS(zzz_nope = 1), DROP PRIMARY KEY IF EXISTS",
            "Unknown option: zzz_nope at [1:27]",
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(zzz_nope = 1)",
            "Unknown option: zzz_nope at [1:55]",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD PRIMARY KEY (x) NOT ENFORCED, ADD \
             PRIMARY KEY (label) NOT ENFORCED",
            "ALTER TABLE only supports one ADD PRIMARY KEY action at [1:81]",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD CONSTRAINT c CHECK (x > 0)",
            "CHECK CONSTRAINT is not supported at [1:47]",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ALTER CONSTRAINT IF EXISTS c SET \
             OPTIONS(description = 'y')",
            "ALTER TABLE ALTER CONSTRAINT SET OPTIONS is not supported at [1:47]",
        ),
    ]);
    assert_resolves(&[
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t SET OPTIONS(description = 'x')",
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t DROP CONSTRAINT IF EXISTS c",
    ]);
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
    assert_resolves(&["ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x')"]);
}

#[test]
fn table_options_are_checked_in_one_left_to_right_scan() {
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description='x', \
             description='y', use_longest_match=true)",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description='x', \
             use_longest_match=true, description='y')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(use_longest_match=true, \
             description='x', description='y')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description='x'), PRIMARY KEY(a) NOT ENFORCED OPTIONS(description='x'))",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY(a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description='x')) OPTIONS(use_longest_match=true)",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x')) \
             OPTIONS(use_longest_match=true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x')) \
             OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x'), b INT64, c \
             INT64 OPTIONS(labels=[('a','b')]))",
            "Unsupported option 'labels' in OPTIONS for field c",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name='x'), b INT64 \
             OPTIONS(labels=[('a','b')]), c INT64)",
            "Unsupported option 'labels' in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(labels=[('a','b')], \
             kms_key_name='x'))",
            "Unsupported option 'labels' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 \
             OPTIONS(labels=[('a','b')])> OPTIONS(kms_key_name='x'))",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 OPTIONS(kms_key_name='x'), c \
             INT64 OPTIONS(labels=[('a','b')])>)",
            "Unsupported option 'labels' in OPTIONS for field a.c",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a ARRAY<INT64>) CLUSTER BY a \
             OPTIONS(use_longest_match=true)",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
    ]);
    assert_outcomes(&[(
        "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(zzz_nope = 1, zzz_nope = 2)",
        "Unknown option: zzz_nope at [1:56]",
    )]);
}

#[test]
fn iceberg_format_options_are_refused_by_name() {
    // `file_format` answers whether it is written first or second.
    assert_bigquery_restrictions(&[
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
             table_format = 'ICEBERG')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(table_format = 'ICEBERG', \
             file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x OPTIONS(file_format = 'PARQUET') AS SELECT 1 AS a",
            "file_format is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x OPTIONS(table_format = 'ICEBERG') AS SELECT 1 AS a",
            "table_format is not supported",
        ),
        (
            "ALTER TABLE sq_scratch.ff_x SET OPTIONS(file_format = 'PARQUET')",
            "file_format is not supported",
        ),
        (
            "ALTER TABLE sq_scratch.ff_x SET OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
    ]);
}

#[test]
fn other_table_option_errors_are_reported_before_the_iceberg_format_refusal() {
    // Each pair holds in both written orders.
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(use_longest_match = true, \
                 file_format = 'PARQUET')",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(require_partition_filter = true, \
                 file_format = 'PARQUET')",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
                 TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 require_partition_filter = true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
                 TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 expiration_timestamp = (SELECT CURRENT_TIMESTAMP()))",
            "Expected constant expression but found unsupported statement or clause; failed to \
                 evaluate 'expiration_timestamp' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 1)",
            "Expected type STRING; found INT64; failed to set 'file_format' in OPTIONS() at \
                 [1:62]",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a INT64) OPTIONS(file_format = 'PARQUET', \
                 nosuchtableoption = 1)",
            "Unknown option: nosuchtableoption at [1:73]",
        ),
        (
            "CREATE TABLE sq_scratch.ff_x (a STRING OPTIONS(file_format = 'x')) \
                 OPTIONS(table_format = 'ICEBERG')",
            "table_format is not supported",
        ),
    ]);
}

#[test]
fn with_connection_tables_admit_iceberg_format_options() {
    // WITH CONNECTION moves the table onto BigQuery's BigLake path, which refuses neither option.
    assert_resolves(&[
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(file_format = 'PARQUET', table_format = 'ICEBERG', storage_uri = 'gs://b/')",
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(file_format = 'PARQUET')",
        "CREATE TABLE sq_scratch.ice (a INT64) WITH CONNECTION sq_scratch.conn \
         OPTIONS(table_format = 'ICEBERG')",
        "CREATE TABLE sq_scratch.ice WITH CONNECTION sq_scratch.conn \
         OPTIONS(table_format = 'ICEBERG') AS SELECT 1 AS a",
    ]);
}

#[test]
fn duplicate_option_names_are_refused() {
    assert_bigquery_restrictions(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS (description='x', \
             description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(DeScRiPtIoN='x', \
             DESCRIPTION='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(friendly_name='x', \
             description='p', friendly_name='y', description='q')",
            "'friendly_name' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz OPTIONS(description='x', description='y') AS \
             SELECT 1 AS a",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description='x', description='y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(description='x', description='y') AS \
             SELECT 1 AS a",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE SCHEMA sq_scratch_probe_zz OPTIONS(description='x', description='y')",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(description='x', \
             description='y'))",
            "'description' is specified more than once in OPTIONS for field a",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, b INT64 OPTIONS(description='x', \
             description='y'))",
            "'description' is specified more than once in OPTIONS for field b",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a STRUCT<b INT64 OPTIONS(description='x', \
             description='y')>)",
            "'description' is specified more than once in OPTIONS for field a.b",
        ),
    ]);
}

#[test]
fn an_option_is_checked_by_name_then_value_then_operator() {
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) \
                  OPTIONS(zzz_not_an_option = nosuchcolumn)",
            "Unknown option: zzz_not_an_option at [1:56]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(zzz_not_an_option += ['a'])",
            "Unknown option: zzz_not_an_option at [1:42]",
        ),
        (
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64) OPTIONS(description += ['a'])",
            "Option description value has type ARRAY<STRING> which cannot be coerced to \
                   expected type STRING at [1:71]",
        ),
        (
            "ALTER TABLE sq_scratch.sweep SET OPTIONS(description += 'a')",
            "Operators '+=' and '-=' are not allowed for option description at [1:42]",
        ),
        (
            "ALTER TABLE sq_scratch.nosuchtable_zz SET OPTIONS(zzz_not_an_option = 1)",
            "Unknown option: zzz_not_an_option at [1:51]",
        ),
    ]);
}
