use bigquerysql::{parse, parse_script, service::StatementType};

fn statement_type(sql: &str) -> Option<StatementType> {
    parse(sql).expect("should parse").kind.statement_type()
}

fn script_statement_type(sql: &str) -> Option<StatementType> {
    let script = parse_script(sql).expect("should parse");
    let [statement] = &script.statements.statements[..] else {
        panic!("{sql} was expected to be one statement");
    };
    statement.kind.statement_type()
}

fn assert_real_bigquery_says(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(
            statement_type(sql).map(StatementType::as_str),
            Some(*want),
            "real_bigquery answered statementType {want} for {sql}",
        );
    }
}

fn assert_real_bigquery_names_no_statement_type(cases: &[(&str, &str)]) {
    for (sql, why) in cases {
        assert_eq!(
            statement_type(sql),
            None,
            "real_bigquery gave no statementType for {sql}: {why}",
        );
    }
}

#[test]
fn each_created_object_carries_its_own_type() {
    assert_real_bigquery_says(&[
        (
            "CREATE EXTERNAL TABLE ds.t OPTIONS (format = 'CSV', uris = ['gs://b/o'])",
            "CREATE_EXTERNAL_TABLE",
        ),
        (
            "CREATE SNAPSHOT TABLE ds.s CLONE ds.t",
            "CREATE_SNAPSHOT_TABLE",
        ),
        (
            "CREATE ROW ACCESS POLICY p ON ds.t FILTER USING (TRUE)",
            "CREATE_ROW_ACCESS_POLICY",
        ),
        ("CREATE SEARCH INDEX i ON ds.t (a)", "CREATE_SEARCH_INDEX"),
    ]);
}

#[test]
fn each_dropped_object_carries_its_own_type() {
    assert_real_bigquery_says(&[
        ("DROP EXTERNAL TABLE ds.t", "DROP_EXTERNAL_TABLE"),
        ("DROP SNAPSHOT TABLE ds.s", "DROP_SNAPSHOT_TABLE"),
        ("DROP SEARCH INDEX i ON ds.t", "DROP_SEARCH_INDEX"),
        ("DROP ROW ACCESS POLICY p ON ds.t", "DROP_ROW_ACCESS_POLICY"),
    ]);
}

#[test]
fn dropping_every_row_access_policy_reports_the_singular_type() {
    assert_real_bigquery_says(&[(
        "DROP ALL ROW ACCESS POLICIES ON ds.t",
        "DROP_ROW_ACCESS_POLICY",
    )]);
}

#[test]
fn a_vector_index_reports_its_own_type_rather_than_the_search_index_one() {
    assert_real_bigquery_says(&[
        (
            "CREATE VECTOR INDEX i ON ds.t (a) OPTIONS (index_type = 'IVF', \
             distance_type = 'EUCLIDEAN')",
            "CREATE_VECTOR_INDEX",
        ),
        ("DROP VECTOR INDEX i ON ds.t", "DROP_VECTOR_INDEX"),
        ("DROP VECTOR INDEX IF EXISTS i ON ds.t", "DROP_VECTOR_INDEX"),
    ]);
}

#[test]
fn undropping_a_schema_carries_its_own_type() {
    assert_real_bigquery_says(&[
        ("UNDROP SCHEMA ds", "UNDROP_SCHEMA"),
        ("UNDROP SCHEMA IF NOT EXISTS ds", "UNDROP_SCHEMA"),
    ]);
}

#[test]
fn a_grant_and_a_revoke_name_the_object_kind_they_act_on() {
    #[rustfmt::skip]
    assert_real_bigquery_says(&[
        ("GRANT `roles/bigquery.dataViewer` ON TABLE ds.t TO 'user:a@b.c'", "GRANT_ON_TABLE"),
        ("GRANT `roles/bigquery.dataViewer` ON table ds.t TO 'user:a@b.c'", "GRANT_ON_TABLE"),
        ("GRANT `roles/bigquery.dataViewer` ON `TABLE` ds.t TO 'user:a@b.c'", "GRANT_ON_TABLE"),
        ("GRANT `roles/bigquery.dataViewer` ON SCHEMA ds TO 'user:a@b.c'", "GRANT_ON_SCHEMA"),
        ("REVOKE `roles/bigquery.dataViewer` ON TABLE ds.t FROM 'user:a@b.c'", "REVOKE_ON_TABLE"),
        ("REVOKE `roles/bigquery.dataViewer` ON SCHEMA ds FROM 'user:a@b.c'", "REVOKE_ON_SCHEMA"),
    ]);
}

#[test]
fn a_materialized_view_is_granted_on_under_the_type_a_view_answers() {
    assert_real_bigquery_says(&[
        (
            "GRANT `roles/bigquery.dataViewer` ON MATERIALIZED VIEW ds.mv TO 'user:a@b.c'",
            "GRANT_ON_VIEW",
        ),
        (
            "GRANT `roles/bigquery.dataViewer` ON materialized view ds.mv TO 'user:a@b.c'",
            "GRANT_ON_VIEW",
        ),
        (
            "GRANT `roles/bigquery.dataViewer` ON `MATERIALIZED` `VIEW` ds.mv TO 'user:a@b.c'",
            "GRANT_ON_VIEW",
        ),
        (
            "REVOKE `roles/bigquery.dataViewer` ON MATERIALIZED VIEW ds.mv FROM 'user:a@b.c'",
            "REVOKE_ON_VIEW",
        ),
    ]);
}

#[test]
fn a_grant_on_an_object_kind_the_service_refuses_has_no_statement_type() {
    assert_real_bigquery_names_no_statement_type(&[
        (
            "GRANT `roles/bigquery.dataViewer` ON EXTERNAL TABLE ds.t TO 'user:a@b.c'",
            "Invalid object type for GRANT statement: EXTERNAL TABLE at [1:1]",
        ),
        (
            "GRANT `roles/bigquery.dataViewer` ON MODEL ds.m TO 'user:a@b.c'",
            "Invalid object type for GRANT statement: MODEL at [1:1]",
        ),
        (
            "GRANT `roles/bigquery.dataViewer` ON ds.t TO 'user:a@b.c'",
            "object_type is required, but missing at [1:1]",
        ),
    ]);
}

#[test]
fn the_statement_that_moves_data_out_or_in_carries_its_own_type() {
    assert_real_bigquery_says(&[
        (
            "EXPORT DATA OPTIONS (uri = 'gs://b/o') AS SELECT 1 AS a",
            "EXPORT_DATA",
        ),
        (
            "EXPORT MODEL ds.m OPTIONS (uri = 'gs://b/o')",
            "EXPORT_MODEL",
        ),
        (
            "LOAD DATA INTO ds.t FROM FILES (uris = ['gs://b/o'])",
            "LOAD_DATA",
        ),
    ]);
}

#[test]
fn a_procedural_construct_has_no_statement_type_of_its_own() {
    for sql in [
        "IF TRUE THEN SELECT 1; END IF",
        "WHILE FALSE DO SELECT 1; END WHILE",
        "FOR row IN (SELECT 1 AS a) DO SELECT 1; END FOR",
        "DECLARE x INT64",
        "BEGIN SELECT 1; END",
        "SET x = 1",
        "RAISE USING MESSAGE = 'x'",
    ] {
        assert_eq!(script_statement_type(sql), None, "{sql}");
    }
}

#[test]
fn a_statement_the_service_refuses_outright_has_no_statement_type() {
    assert_real_bigquery_names_no_statement_type(&[
        (
            "CREATE AI INDEX i ON ds.t (a)",
            "CREATE AI INDEX is not supported",
        ),
        ("DROP AI INDEX i ON ds.t", "DROP AI INDEX is not supported"),
        (
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "Statement not supported: SetTransactionStatement at [1:1]",
        ),
    ]);
}

#[test]
fn a_statement_with_empty_query_statistics_stays_unmapped() {
    // ASSUMED: reachable live failures empty statistics before proving a type.
    assert_real_bigquery_names_no_statement_type(&[
        (
            "ALTER SEARCH INDEX i ON ds.t SET OPTIONS (analyzer = 'LOG_ANALYZER')",
            "a job that ran it came back DONE with `statistics.query` empty",
        ),
        (
            "ALTER VECTOR INDEX i ON ds.t SET OPTIONS (index_type = 'IVF')",
            "a job that ran it came back DONE with `statistics.query` empty",
        ),
        (
            "EXPORT TABLE METADATA FROM ds.t",
            "a job that ran it came back DONE with `statistics.query` empty",
        ),
    ]);
}

#[test]
fn dynamic_sql_reports_the_script_it_becomes_rather_than_a_type_of_its_own() {
    assert_eq!(
        statement_type("EXECUTE IMMEDIATE 'SELECT 1'"),
        None,
        "a lone EXECUTE IMMEDIATE reports SCRIPT to real_bigquery, as a lone DECLARE does, \
         so that reading belongs to the statement list and not to this statement",
    );
}
