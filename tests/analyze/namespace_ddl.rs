use super::{assert_outcomes, catalog, request, resolved};
use bigquerysql::ErrorKind;

fn invalid_project(project: &str) -> String {
    format!(
        "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase letters, digits, \
         or dashes. Some project IDs also include domain name separated by a colon. IDs must \
         start with a letter and may not end with a dash."
    )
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
}
