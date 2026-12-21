use super::{assert_outcomes, catalog, request, resolved};
use bigquerysql::ErrorKind;

#[test]
fn each_statement_builds_its_own_resolved_node() {
    assert_eq!(
        resolved("CREATE CONNECTION `us.c` OPTIONS(connection_type = 'CLOUD_RESOURCE')")
            .lines()
            .next(),
        Some("CreateConnectionStmt"),
    );
    assert_eq!(
        resolved("CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')")
            .lines()
            .next(),
        Some("CreateExternalSchemaStmt"),
    );
    assert_eq!(
        resolved("UNDROP SCHEMA ds").lines().next(),
        Some("UndropStmt SCHEMA"),
    );
}

#[test]
fn a_request_checks_the_schema_location_before_analysis() {
    for (sql, reply) in [
        (
            "  CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:3]",
        ),
        (
            "CREATE SCHEMA `bad name!` OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere', description=1)",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location=zz_ident, description=1)",
            "Unrecognized name: zz_ident; failed to set 'location' in OPTIONS() at [1:40]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location = CONCAT(US, 'x'))",
            "Unrecognized name: US; failed to set 'location' in OPTIONS() at [1:49]",
        ),
    ] {
        assert_eq!(
            request(sql, &catalog()).expect_err(sql).to_string(),
            reply,
            "for `{sql}`"
        );
    }
    for sql in [
        "CREATE SCHEMA sq_zz_s OPTIONS(location=NULL)",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='Us')",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='northamerica-south1')",
        "CREATE SCHEMA sq_zz_s OPTIONS(location=LOWER('US'))",
        "CREATE SCHEMA sq_zz_s OPTIONS(location=UPPER('us'))",
    ] {
        request(sql, &catalog()).unwrap_or_else(|e| panic!("`{sql}` should be accepted: {e:?}"));
    }
    // BigQuery accepts the collated location, which cannot be folded before analysis.
    assert!(
        request(
            "CREATE SCHEMA sq_zz_s OPTIONS(location=LOWER(COLLATE('US','und:ci')))",
            &catalog()
        )
        .is_err_and(|e| e.kind() == ErrorKind::Unsupported)
    );
}

#[test]
fn create_or_replace_schema_is_refused() {
    assert_outcomes(&[
        (
            "CREATE OR REPLACE SCHEMA sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
        (
            "  CREATE OR REPLACE SCHEMA sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:3]",
        ),
        (
            "CREATE OR REPLACE SCHEMA IF NOT EXISTS sq_scratch_probe_zz",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
        (
            "CREATE OR REPLACE SCHEMA sq_scratch_probe_zz OPTIONS(zzz_not_an_option = 1)",
            "OR REPLACE is not allowed with CREATE SCHEMA. at [1:1]",
        ),
    ]);
}
