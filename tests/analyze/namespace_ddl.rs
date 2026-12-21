use super::{
    ACCEPTED, assert_bigquery_restrictions, assert_divergences, assert_outcomes, assert_resolves,
    assert_unsupported, catalog, request, resolved,
};
use bigquerysql::ErrorKind;

const BARE_CONNECTION: &str = "connection name \"zz_bare_conn\" cannot be resolved: cannot determine project name or \
     location.";
const SPANNER_SOURCE: &str =
    "google-cloudspanner:/projects/bigquerytest-503519/instances/i/databases/d";

fn invalid_project(project: &str) -> String {
    format!(
        "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase letters, digits, \
         or dashes. Some project IDs also include domain name separated by a colon. IDs must \
         start with a letter and may not end with a dash."
    )
}

#[test]
fn an_unknown_option_is_reported_before_the_name_and_the_dataset_lookup() {
    assert_outcomes(&[
        (
            "CREATE CONNECTION zz_bare_conn OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:40]",
        ),
        (
            "CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'CLOUD_RESOURCE')",
            BARE_CONNECTION,
        ),
        (
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:45]",
        ),
        (
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(description = 'x')",
            "CREATE EXTERNAL SCHEMA requires the option: external_source",
        ),
        (
            "CREATE EXTERNAL SCHEMA sq_scratch OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:43]",
        ),
        (
            "UNDROP SCHEMA zz_no_such_ds OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:37]",
        ),
        (
            "UNDROP SCHEMA IF NOT EXISTS zz_no_such_ds OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:51]",
        ),
    ]);
}

#[test]
fn or_replace_is_refused_by_two_rules_of_different_rank() {
    let guarded = format!(
        "CREATE OR REPLACE EXTERNAL SCHEMA IF NOT EXISTS zz_ext_probe \
         OPTIONS(external_source = '{SPANNER_SOURCE}')"
    );
    assert_outcomes(&[
        (
            "CREATE OR REPLACE EXTERNAL SCHEMA es OPTIONS(zz_not_an_option = 1)",
            "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA. at [1:1]",
        ),
        (
            guarded.as_str(),
            "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA. at [1:1]",
        ),
        // The connection's refusal has no position, so the option map answers first.
        (
            "CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:51]",
        ),
        (
            "CREATE OR REPLACE CONNECTION zz_bare_conn OPTIONS(connection_type = 'X')",
            "CREATE OR REPLACE CONNECTION is not supported",
        ),
        (
            "CREATE OR REPLACE CONNECTION zz_bare_conn \
             OPTIONS(connection_type = 'CLOUD_RESOURCE', connection_type = 'CLOUD_SQL')",
            "CREATE OR REPLACE CONNECTION is not supported",
        ),
        (
            "CREATE OR REPLACE CONNECTION IF NOT EXISTS zz_bare_conn \
             OPTIONS(zz_not_an_option = 1)",
            "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION. at [1:1]",
        ),
    ]);
}

#[test]
fn a_three_part_schema_name_is_refused_for_its_project() {
    // An external schema lives in the dataset namespace, so `a.b` is the project.
    let refused = invalid_project("a.b");
    let refused = refused.as_str();
    assert_outcomes(&[
        (
            "CREATE EXTERNAL SCHEMA `a.b.c` OPTIONS(zz_not_an_option = 1)",
            refused,
        ),
        (
            "UNDROP SCHEMA `a.b.c` OPTIONS(zz_not_an_option = 1)",
            refused,
        ),
        (
            "ALTER EXTERNAL SCHEMA `a.b.c` SET OPTIONS(zz_not_an_option = 1)",
            refused,
        ),
        ("DROP EXTERNAL SCHEMA IF EXISTS `a.b.c`", refused),
    ]);
    assert_resolves(&[
        "CREATE EXTERNAL SCHEMA `bigquerytest-503519.ds` OPTIONS(external_source = 'x')",
    ]);
}

#[test]
fn a_colon_without_a_dotted_domain_is_in_the_dataset_name() {
    let colon = |name: &str| {
        format!(
            "Project name needs to be separated by dot from dataset name, not by colon in Dataset \
             name \"{name}\"."
        )
    };
    let cases: Vec<(String, String)> = [
        "FOO:bar.ds",
        "foo_bar:baz.ds",
        "google-com:foo.ds",
        ":foo.ds",
        "zz:ds",
        "bigquerytest-503519.zz:ds",
        "a.b.zz:ds",
        "goo.com:foo.zz:ds",
        "a:b.c.ds",
    ]
    .iter()
    .map(|name| (format!("DROP EXTERNAL SCHEMA `{name}`"), colon(name)))
    .chain(
        [
            "UNDROP SCHEMA `FOO:bar.ds`",
            "UNDROP SCHEMA `FOO:bar.ds` OPTIONS(zz_not_an_option = 1)",
            "UNDROP SCHEMA `FOO:bar.ds` FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            "CREATE EXTERNAL SCHEMA `FOO:bar.ds` OPTIONS(external_source = 'x')",
            "ALTER EXTERNAL SCHEMA `FOO:bar.ds` SET OPTIONS(description = 'x')",
        ]
        .iter()
        .map(|sql| ((*sql).to_owned(), colon("FOO:bar.ds"))),
    )
    .collect();
    let cases: Vec<(&String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql, reply.as_str()))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn a_project_domain_is_split_at_the_first_colon() {
    // Upper case and underscores pass in the domain half and are refused in the id half.
    assert_resolves(&[
        "DROP EXTERNAL SCHEMA `foo_bar.com:baz.ds`",
        "DROP EXTERNAL SCHEMA `google.com:foo.ds`",
    ]);
    let cases: Vec<(String, String)> = [
        "google.com:FOO",
        "google.com:",
        "a.b:c:d",
        "google.com:foo:bar",
    ]
    .iter()
    .map(|project| {
        (
            format!("DROP EXTERNAL SCHEMA `{project}.ds`"),
            invalid_project(project),
        )
    })
    .collect();
    let cases: Vec<(&String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql, reply.as_str()))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn a_connection_clause_is_resolved_before_the_option_map() {
    // Every WITH CONNECTION site raises the catalog's own sentence.
    assert_divergences(&[(
        "CREATE EXTERNAL SCHEMA zz_ext_probe WITH CONNECTION `us.zz_no_such_conn` \
         OPTIONS(zz_not_an_option = 1)",
        "Connection not found: us.zz_no_such_conn at [1:53]",
        "Not found: Connection zz_no_such_conn",
    )]);
}

#[test]
fn a_required_option_is_read_after_the_option_map() {
    assert_outcomes(&[
        (
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(description = 'x')",
            "CREATE CONNECTION must specify a type",
        ),
        (
            "CREATE CONNECTION `us.zz_conn_probe` OPTIONS()",
            "CREATE CONNECTION must specify a type",
        ),
        (
            "CREATE EXTERNAL SCHEMA sq_scratch OPTIONS(description = 'x')",
            "CREATE EXTERNAL SCHEMA requires the option: external_source",
        ),
    ]);
    // The analyzer reads no dataset state.
    assert_divergences(&[(
        &format!("CREATE EXTERNAL SCHEMA sq_scratch OPTIONS(external_source = '{SPANNER_SOURCE}')"),
        ACCEPTED,
        "Already Exists: Dataset bigquerytest-503519:sq_scratch",
    )]);
}

#[test]
fn a_connection_name_needs_a_location_part() {
    assert_outcomes(&[
        (
            "CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'CLOUD_RESOURCE')",
            BARE_CONNECTION,
        ),
        (
            "ALTER CONNECTION zz_bare_conn SET OPTIONS(description = 'x')",
            BARE_CONNECTION,
        ),
        ("DROP CONNECTION zz_bare_conn", BARE_CONNECTION),
        ("DROP CONNECTION IF EXISTS zz_bare_conn", BARE_CONNECTION),
    ]);
    assert_resolves(&[
        "CREATE CONNECTION `a.b.c.d` OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "CREATE CONNECTION `zz_not_a_region.c` OPTIONS(connection_type = 'CLOUD_RESOURCE')",
        "ALTER CONNECTION `a.b.c.d` SET OPTIONS(description = 'x')",
    ]);
}

#[test]
fn a_connection_is_never_resolved_during_analysis() {
    assert_resolves(&[
        "ALTER CONNECTION `us.zz_no_such_conn` SET OPTIONS(description = 'x')",
        "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` SET OPTIONS(description = 'x')",
        "DROP CONNECTION `us.zz_no_such_conn`",
        "DROP CONNECTION IF EXISTS `us.zz_no_such_conn`",
    ]);
}

#[test]
fn an_altered_connection_or_external_schema_takes_fewer_options() {
    assert_outcomes(&[
        (
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` \
             SET OPTIONS(connection_type = 'CLOUD_RESOURCE')",
            "Unknown option: connection_type at [1:61]",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(labels = [('a', 'b')])",
            "Unknown option: labels at [1:37]",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(kms_key_name = 'k')",
            "Unknown option: kms_key_name at [1:37]",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(external_source = 'x')",
            "Unknown option: external_source at [1:38]",
        ),
        (
            "ALTER EXTERNAL SCHEMA IF EXISTS zz_no_such_ext SET OPTIONS(location = 1)",
            "Unknown option: location at [1:60]",
        ),
        (
            "CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(location = 1)",
            "Expected type STRING; found INT64; failed to set 'location' in OPTIONS() at [1:56]",
        ),
    ]);
}

#[test]
fn each_option_list_names_itself_in_its_refusals() {
    assert_outcomes(&[
        (
            "CREATE CONNECTION `us.c` OPTIONS(connection_type = 'X', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in Create Connection OPTIONS",
        ),
        (
            "CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "UNDROP SCHEMA ds OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in UNDROP OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in Alter Connection OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in external schema OPTIONS",
        ),
        (
            "CREATE CONNECTION `us.zz_conn_probe` \
             OPTIONS(connection_type = 'CLOUD_RESOURCE', connection_type = 'CLOUD_SQL')",
            "'connection_type' is specified more than once in Create Connection OPTIONS",
        ),
        (
            "CREATE CONNECTION zz_bare_conn \
             OPTIONS(connection_type = 'CLOUD_RESOURCE', connection_type = 'CLOUD_SQL')",
            "'connection_type' is specified more than once in Create Connection OPTIONS",
        ),
        (
            "CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'a', external_source = 'b')",
            "'external_source' is specified more than once in schema OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(description = 'x', description = 'y')",
            "'description' is specified more than once in Alter Connection OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(friendly_name = 'x', FRIENDLY_NAME = 'y')",
            "'friendly_name' is specified more than once in Alter Connection OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'x', description = 'y')",
            "'description' is specified more than once in external schema OPTIONS",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(description = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in Alter Connection OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = (SELECT 'x'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in external schema OPTIONS",
        ),
    ]);
}

#[test]
fn an_altered_option_list_is_read_once_left_to_right() {
    // Each option is read for its name, then for a repeat, then for a constant value.
    assert_outcomes(&[
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'x', description = 'y', \
             use_longest_match = true)",
            "'description' is specified more than once in external schema OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(use_longest_match = true, description = \
             (SELECT 'x'))",
            "Unsupported option 'use_longest_match' in external schema OPTIONS",
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = (SELECT 'x'), description = 'y')",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'description' in external schema OPTIONS",
        ),
        (
            "ALTER CONNECTION IF EXISTS `us.zz_no_such_conn` \
             SET OPTIONS(zz_not_an_option = 1, description = 'x', description = 'y')",
            "Unknown option: zz_not_an_option at [1:61]",
        ),
        (
            "ALTER CONNECTION zz_bare_conn SET OPTIONS(description = 'x', description = 'y')",
            BARE_CONNECTION,
        ),
        (
            "ALTER CONNECTION zz_bare_conn SET OPTIONS(use_longest_match = true)",
            BARE_CONNECTION,
        ),
    ]);
}

#[test]
fn an_undrop_snapshot_must_be_a_timestamp() {
    // Unlike a table snapshot, NULL answers as INT64 and no type is cast.
    let cases: Vec<(String, String)> = [
        ("1", "INT64"),
        ("IF(TRUE, 1, 2)", "INT64"),
        ("1.5", "FLOAT64"),
        ("IF(TRUE, 1.5, 2.5)", "FLOAT64"),
        ("1/0", "FLOAT64"),
        ("NUMERIC '1'", "NUMERIC"),
        ("BIGNUMERIC '1'", "BIGNUMERIC"),
        ("TRUE", "BOOL"),
        ("b'x'", "BYTES"),
        ("TIME '12:00:00'", "TIME"),
        ("DATE '2026-09-16'", "DATE"),
        ("CURRENT_DATE()", "DATE"),
        ("DATETIME '2026-09-16'", "DATETIME"),
        ("CURRENT_DATETIME()", "DATETIME"),
        ("CONCAT('2026-', '09-15')", "STRING"),
        ("JSON '1'", "JSON"),
        ("[1,2]", "ARRAY<INT64>"),
        ("STRUCT(1 AS a)", "STRUCT<a INT64>"),
        ("INTERVAL 1 DAY", "INTERVAL"),
        ("RANGE<DATE> '[2026-01-01, 2026-02-01)'", "RANGE<DATE>"),
        ("ST_GEOGPOINT(0,0)", "GEOGRAPHY"),
        ("NULL", "INT64"),
        ("CAST(NULL AS INT64)", "INT64"),
        ("ERROR('x')", "INT64"),
        ("IF(TRUE, NULL, NULL)", "INT64"),
        ("RAND()", "FLOAT64"),
        ("GENERATE_UUID()", "STRING"),
    ]
    .iter()
    .map(|(expression, ty)| {
        (
            format!("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF {expression}"),
            format!(
                "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type {ty} at [1:40]"
            ),
        )
    })
    .collect();
    let cases: Vec<(&String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql, reply.as_str()))
        .collect();
    assert_outcomes(&cases);
    assert_outcomes(&[
        (
            "UNDROP SCHEMA zz_no_such_ds FOR SYSTEM_TIME AS OF 1 OPTIONS(zz_not_an_option = 1)",
            "FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type INT64 at [1:51]",
        ),
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF '2026-09-16'",
            ACCEPTED,
        ),
        (
            "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn an_undrop_snapshot_constness_is_read_after_the_option_map() {
    // The sentence lacks the tail a table snapshot's carries.
    assert_outcomes(&[
        (
            "UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())",
            "Expected constant expression but found unsupported statement or clause",
        ),
        (
            "UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF \
             IF(TRUE,CURRENT_TIMESTAMP(),TIMESTAMP_SECONDS(CAST(RAND() AS INT64)))",
            "Found unsupported function call 'RAND'",
        ),
        (
            "UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
             OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:85]",
        ),
        (
            "UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
             OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in UNDROP OPTIONS",
        ),
        (
            "UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP()) \
             OPTIONS(location = (SELECT 'US'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'location' in OPTIONS()",
        ),
    ]);
}

#[test]
fn undrop_leaves_dataset_state_and_locations_to_execution() {
    assert_resolves(&[
        "UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF TIMESTAMP '2020-01-01'",
        "UNDROP SCHEMA IF NOT EXISTS ds",
        "UNDROP SCHEMA no_such_ds",
    ]);
    // The last location wins and is checked against a list that is not closed here.
    assert_divergences(&[
        (
            "UNDROP SCHEMA zz_no_such_ds OPTIONS(location = 'a', location = 'b')",
            ACCEPTED,
            "Invalid location 'b' at [1:1]",
        ),
        (
            "UNDROP SCHEMA IF NOT EXISTS zz_no_such_ds",
            ACCEPTED,
            "Not found: Dataset bigquerytest-503519:zz_no_such_ds",
        ),
    ]);
}

#[test]
fn a_connection_type_value_is_not_checked() {
    // The accepted connection types are not enumerated.
    assert_divergences(&[(
        "CREATE CONNECTION `us.zz_conn_probe` OPTIONS(connection_type = 'NOT_A_TYPE')",
        ACCEPTED,
        "Unsupported connection type: NOT_A_TYPE",
    )]);
    assert_outcomes(&[(
        "CREATE CONNECTION zz_bare_conn OPTIONS(connection_type = 'NOT_A_TYPE')",
        BARE_CONNECTION,
    )]);
}

#[test]
fn an_external_source_is_never_validated() {
    // Validating a source means contacting it.
    assert_outcomes(&[(
        &format!(
            "CREATE EXTERNAL SCHEMA IF NOT EXISTS sq_scratch OPTIONS(external_source = \
             '{SPANNER_SOURCE}')"
        ),
        ACCEPTED,
    )]);
    assert_divergences(&[
        (
            "CREATE EXTERNAL SCHEMA IF NOT EXISTS sq_scratch_zz_ext OPTIONS (external_source = \
             'x')",
            ACCEPTED,
            "x does not contain a valid external source.",
        ),
        (
            "CREATE EXTERNAL SCHEMA IF NOT EXISTS sq_scratch OPTIONS (external_source = \
             'google-cloudspanner:x')",
            ACCEPTED,
            "google-cloudspanner:x does not contain a valid external source.",
        ),
    ]);
    assert_resolves(&["CREATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')"]);
}

#[test]
fn a_public_or_private_external_schema_is_refused() {
    const REFUSED: &str =
        "CREATE EXTERNAL SCHEMA with PUBLIC or PRIVATE modifiers is not supported at [1:1]";
    assert_outcomes(&[
        (
            "CREATE PUBLIC EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
            REFUSED,
        ),
        (
            "CREATE PRIVATE EXTERNAL SCHEMA es OPTIONS(external_source = 'x')",
            REFUSED,
        ),
        (
            "CREATE PUBLIC EXTERNAL SCHEMA zz_ext_probe OPTIONS(zz_not_an_option = 1)",
            REFUSED,
        ),
    ]);
}

#[test]
fn a_temp_external_schema_is_refused_after_the_option_map() {
    const TEMP: &str = "CREATE TEMP EXTERNAL SCHEMA is unsupported";
    let three_parts = invalid_project("a.b");
    assert_outcomes(&[
        (
            "CREATE TEMP EXTERNAL SCHEMA zz_ext_probe OPTIONS(external_source = 'x')",
            TEMP,
        ),
        (
            "CREATE TEMPORARY EXTERNAL SCHEMA zz_ext_probe OPTIONS(external_source = 'x')",
            TEMP,
        ),
        (
            "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(description = 'x')",
            TEMP,
        ),
        (
            "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(external_source = 'a', external_source = 'b')",
            TEMP,
        ),
        (
            "CREATE TEMP EXTERNAL SCHEMA es OPTIONS(use_longest_match = true)",
            TEMP,
        ),
        (
            "CREATE TEMP EXTERNAL SCHEMA zz_ext_probe OPTIONS(zz_not_an_option = 1)",
            "Unknown option: zz_not_an_option at [1:50]",
        ),
        (
            "CREATE TEMP EXTERNAL SCHEMA `a.b.c` OPTIONS(external_source = 'x')",
            three_parts.as_str(),
        ),
        (
            "CREATE OR REPLACE TEMP EXTERNAL SCHEMA zz_ext_probe OPTIONS(external_source = 'x')",
            "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA. at [1:1]",
        ),
    ]);
}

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
    assert_resolves(&[
        "CREATE SCHEMA IF NOT EXISTS sq_scratch_probe_zz",
        "CREATE OR REPLACE TABLE sq_scratch.opt_probe_zz (a INT64)",
        "CREATE OR REPLACE VIEW sq_scratch.opt_probe_vzz AS SELECT 1 AS a",
    ]);
}

#[test]
fn alter_schema_admits_its_own_option_set() {
    // BigQuery answers four admitted names with a complaint about the value, which only a site
    // admitting the name reaches. Unlike CREATE SCHEMA, ALTER SCHEMA admits failover_reservation
    // and primary_replica and calls replica_kms_key an unknown option.
    assert_resolves(&[
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_kms_key_name = 'k')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_partition_expiration_days = 3.0)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_rounding_mode = 'ROUND_HALF_EVEN')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(default_table_expiration_days = 3.0)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(description = 'x')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(failover_reservation = 'r')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(friendly_name = 'f')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(is_case_insensitive = true)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(labels = [('k', 'v')])",
        "ALTER SCHEMA sq_scratch SET OPTIONS(max_time_travel_hours = 48)",
        "ALTER SCHEMA sq_scratch SET OPTIONS(primary_replica = 'r')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(storage_billing_model = 'LOGICAL')",
        "ALTER SCHEMA sq_scratch SET OPTIONS(tags = [('k', 'v')])",
    ]);
    assert_bigquery_restrictions(&[
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(replica_kms_key = 'k')",
            "Unknown option: replica_kms_key",
        ),
        (
            "ALTER SCHEMA sq_scratch SET OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
    ]);
}

#[test]
fn alter_schema_reports_its_location_option_first() {
    // Then a repeated name, use_longest_match, replica_kms_key and the one-action rule.
    // At BigQuery, location even outranks the dataset lookup.
    assert_outcomes(&[
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU'), SET OPTIONS(description = 'x')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x'), SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU'), SET DEFAULT COLLATE 'und:ci'",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(use_longest_match = true, location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k', location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(location = 'EU', location = 'US')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA IF EXISTS s SET OPTIONS(location = 'EU')",
            "Unknown option: location",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', \
             use_longest_match = true)",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x', description = 'y', \
             replica_kms_key = 'k')",
            "'description' is specified more than once in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k', use_longest_match = true)",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(use_longest_match = true), SET OPTIONS(description = 'x')",
            "Unsupported option 'use_longest_match' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(replica_kms_key = 'k'), SET OPTIONS(description = 'x')",
            "Unknown option: replica_kms_key",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'x'), SET OPTIONS(description = 'y')",
            "ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action",
        ),
    ]);
}

#[test]
fn computed_schema_option_values_are_unsupported() {
    assert_unsupported(&[
        "CREATE SCHEMA s OPTIONS(labels = IF(TRUE, [('a', 'b')], NULL), max_time_travel_hours = 1)",
        "CREATE SCHEMA s OPTIONS(max_time_travel_hours = 1 + 0)",
        "CREATE SCHEMA s OPTIONS(default_table_expiration_days = 1 / 48)",
        "ALTER SCHEMA s SET OPTIONS(storage_billing_model = CONCAT('x', ''))",
    ]);
}

#[test]
fn alter_schema_reports_option_list_errors_before_option_values() {
    // BigQuery judges each option's value before the list refusals this analyzer answers first.
    const LOCATION: &str = "Unknown option: location";
    const UUID_LOCATION: &str = "Found unsupported function call 'GENERATE_UUID'; failed to set \
         'location' in OPTIONS()";
    const UUID_DESCRIPTION: &str = "Found unsupported function call 'GENERATE_UUID'; failed to \
         evaluate 'description' in schema OPTIONS";
    assert_divergences(&[
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(location = GENERATE_UUID())",
            LOCATION,
            UUID_LOCATION,
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(location = (SELECT 'US'))",
            LOCATION,
            "Expected constant expression but found unsupported statement or clause; failed to \
             set 'location' in OPTIONS()",
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(location = GENERATE_UUID(), location = 'US')",
            LOCATION,
            UUID_LOCATION,
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(location = 'US', location = GENERATE_UUID())",
            LOCATION,
            UUID_LOCATION,
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(replica_kms_key = GENERATE_UUID())",
            "Unknown option: replica_kms_key",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate \
             'replica_kms_key' in schema OPTIONS",
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(\
             replica_kms_key = 'key', description = GENERATE_UUID())",
            "Unknown option: replica_kms_key",
            UUID_DESCRIPTION,
        ),
        (
            "ALTER SCHEMA opt_schema SET OPTIONS(\
             description = GENERATE_UUID(), description = 'literal')",
            "'description' is specified more than once in schema OPTIONS",
            UUID_DESCRIPTION,
        ),
    ]);
}
