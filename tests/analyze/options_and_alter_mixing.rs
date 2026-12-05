use super::{
    assert_product_restrictions, assert_resolves, assert_service_replies,
    assert_unpositioned_messages, catalog, err,
};
use bigquerysql::analyze;
use bigquerysql::{AnalysisKind, Span};

#[test]
fn every_options_site_the_service_refuses_outright_is_refused_here() {
    assert_product_restrictions(&[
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
            "CREATE VIEW sq_scratch.opt_probe_vzz OPTIONS(use_longest_match = true) AS SELECT 1 \
             AS a",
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
    assert_eq!(
        err(
            "CREATE TABLE sq_scratch.opt_probe_zz (a INT64, PRIMARY KEY(a) NOT ENFORCED \
             OPTIONS(zzz_nope = 1))"
        )
        .bigquery_string(),
        "Unknown option: zzz_nope at [1:84]",
    );
    for sql in [
        "ALTER TABLE t SET OPTIONS(description = 'x', description = 'y'), DROP PRIMARY KEY IF \
         EXISTS",
        "ALTER TABLE t SET OPTIONS(use_longest_match = true), DROP PRIMARY KEY IF EXISTS",
    ] {
        let error = err(sql);
        assert_eq!(
            error.message(),
            "ALTER TABLE does not support mixing SET OPTIONS and {ADD | DROP} {CONSTRAINT | \
             PRIMARY KEY} actions",
            "for `{sql}`",
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

#[test]
fn an_alter_table_may_not_mix_set_options_with_a_constraint_action() {
    const SET_OPTIONS_FIRST: &str = "ALTER TABLE does not support mixing SET OPTIONS and {ADD | \
                                     DROP} {CONSTRAINT | PRIMARY KEY} actions";
    const CONSTRAINT_FIRST: &str = "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT \
                                    | PRIMARY KEY} and SET OPTIONS actions";
    #[rustfmt::skip]
    assert_unpositioned_messages(&[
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
    ]);

    assert_resolves(&[
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t SET OPTIONS(description = 'x')",
        "ALTER TABLE t DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t DROP CONSTRAINT IF EXISTS c",
    ]);

    assert_service_replies(&[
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
            "ALTER CONSTRAINT SET OPTIONS is not supported at [1:47]",
        ),
    ]);
}

#[test]
fn alter_table_constraint_changes_do_not_support_if_exists() {
    const MESSAGE: &str = "ALTER TABLE with constraint changes does not support IF EXISTS clause";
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
        let error = err(sql);
        assert_eq!(error.message(), MESSAGE, "for `{sql}`");
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::InvalidClause),
            "for `{sql}`"
        );
        assert_eq!(error.span(), Some(Span::new(0, sql.len())), "for `{sql}`");
        assert_eq!(
            error.bigquery_string(),
            format!("{MESSAGE} at [1:1]"),
            "for `{sql}`"
        );
    }

    let indented = "  ALTER TABLE IF EXISTS t DROP PRIMARY KEY";
    assert_eq!(
        err(indented).bigquery_string(),
        format!("{MESSAGE} at [1:3]")
    );

    let sql = "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x')";
    analyze(sql, &catalog())
        .unwrap_or_else(|e| panic!("SET OPTIONS-only statement should resolve: `{sql}`: {e}"));

    assert_eq!(
        err("ALTER TABLE IF EXISTS t ALTER CONSTRAINT IF EXISTS c SET \
             OPTIONS(description = 'y')")
        .message(),
        "ALTER CONSTRAINT SET OPTIONS is not supported"
    );
    assert_eq!(
        err("ALTER TABLE IF EXISTS t ADD COLUMN z INT64").message(),
        "ALTER TABLE with schema changes does not support IF EXISTS clause",
        "a schema change under IF EXISTS is refused by the sibling sentence, not by this one",
    );
}
