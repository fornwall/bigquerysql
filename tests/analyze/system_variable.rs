use super::*;

const SWEPT: &str = "bigquerytest-503519, dry runs 2026-08-10; each type was read off a \
                     deliberate mismatch, `SELECT @@x = STRUCT(1)` printing the left operand's \
                     type in the `No matching signature` listing.";

#[test]
fn the_names_bigquery_has_resolve_with_the_type_it_reports() {
    assert_service_replies_with_evidence(
        &[
            ("SELECT @@dataset_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@project_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@time_zone", ACCEPTED_OUTRIGHT),
            ("SELECT @@location", ACCEPTED_OUTRIGHT),
            ("SELECT @@query_label", ACCEPTED_OUTRIGHT),
            ("SELECT @@reservation", ACCEPTED_OUTRIGHT),
            ("SELECT @@session_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@last_job_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@current_job_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@row_count", ACCEPTED_OUTRIGHT),
            ("SELECT @@error.message", ACCEPTED_OUTRIGHT),
            ("SELECT @@error.statement_text", ACCEPTED_OUTRIGHT),
            ("SELECT @@error.formatted_stack_trace", ACCEPTED_OUTRIGHT),
            ("SELECT @@error.stack_trace", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.job_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.creation_time", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.bytes_processed", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.bytes_billed", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.slot_ms", ACCEPTED_OUTRIGHT),
            ("SELECT @@script.num_child_jobs", ACCEPTED_OUTRIGHT),
        ],
        SWEPT,
    );
}

#[test]
fn each_name_carries_the_type_the_service_prints_for_it() {
    let cases = [
        ("dataset_id", "STRING"),
        ("project_id", "STRING"),
        ("time_zone", "STRING"),
        ("location", "STRING"),
        ("query_label", "STRING"),
        ("reservation", "STRING"),
        ("session_id", "STRING"),
        ("last_job_id", "STRING"),
        ("current_job_id", "STRING"),
        ("row_count", "INT64"),
        ("error.message", "STRING"),
        ("error.statement_text", "STRING"),
        ("error.formatted_stack_trace", "STRING"),
        (
            "error.stack_trace",
            "ARRAY<STRUCT<line INT64, column INT64, filename STRING, location STRING>>",
        ),
        ("script.job_id", "STRING"),
        ("script.creation_time", "TIMESTAMP"),
        ("script.bytes_processed", "INT64"),
        ("script.bytes_billed", "INT64"),
        ("script.slot_ms", "INT64"),
        ("script.num_child_jobs", "INT64"),
    ];
    for (name, ty) in cases {
        let dump = resolved(&format!("SELECT @@{name}"));
        assert!(
            dump.contains(&format!("SystemVariable({name}, type={ty})")),
            "@@{name} is {ty} on the service ({SWEPT}), and the resolved tree says:\n{dump}"
        );
    }
}

#[test]
fn a_name_bigquery_does_not_have_is_unrecognized_rather_than_unported() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT @@nosuchvar",
                "Unrecognized name: @@nosuchvar at [1:8]",
            ),
            ("SELECT @@job_id", "Unrecognized name: @@job_id at [1:8]"),
            ("SELECT @@user", "Unrecognized name: @@user at [1:8]"),
            (
                "SELECT @@default_dataset",
                "Unrecognized name: @@default_dataset at [1:8]",
            ),
            (
                "SELECT @@maximum_bytes_billed",
                "Unrecognized name: @@maximum_bytes_billed at [1:8]",
            ),
        ],
        "The set is BigQuery's rather than GoogleSQL's, so every name here had to be measured. \
         bigquerytest-503519, dry runs 2026-08-10.",
    );
}

#[test]
fn the_whole_path_must_name_a_variable_but_the_message_names_only_its_head() {
    #[rustfmt::skip]
    assert_service_replies_with_evidence(
        &[
            ("SELECT @@dataset_id.foo", "Unrecognized name: @@dataset_id at [1:8]"),
            ("SELECT @@error", "Unrecognized name: @@error at [1:8]"),
            ("SELECT @@script", "Unrecognized name: @@script at [1:8]"),
            ("SELECT @@script.num_bytes_billed", "Unrecognized name: @@script at [1:8]"),
            ("SELECT @@script.session_id", "Unrecognized name: @@script at [1:8]"),
        ],
        "Two rules at once: the lookup takes the whole path, so a trailing name is never a \
         field access, and the message then names the head alone. bigquerytest-503519, dry runs \
         2026-08-10.",
    );
}

#[test]
fn the_head_is_spelled_as_an_identifier_literal_so_a_keyword_is_quoted() {
    assert_service_replies_with_evidence(
        &[
            (
                "SELECT @@current_time",
                "Unrecognized name: @@`current_time` at [1:8]",
            ),
            (
                "SELECT @@current_date",
                "Unrecognized name: @@`current_date` at [1:8]",
            ),
            (
                "SELECT @@current_timestamp",
                "Unrecognized name: @@`current_timestamp` at [1:8]",
            ),
        ],
        "bigquerytest-503519, dry runs 2026-08-10.",
    );
}

#[test]
fn the_name_is_case_insensitive_and_the_double_at_may_stand_apart() {
    assert_service_replies_with_evidence(
        &[
            ("SELECT @@DATASET_ID", ACCEPTED_OUTRIGHT),
            ("SELECT @@Dataset_Id", ACCEPTED_OUTRIGHT),
            ("SELECT @@ dataset_id", ACCEPTED_OUTRIGHT),
            ("SELECT @@`dataset_id`", ACCEPTED_OUTRIGHT),
        ],
        "bigquerytest-503519, dry runs 2026-08-10.",
    );
}

const STACK_TRACE: &str = "A *read* of this name never prints its type in full — it stops at \
    `STRUCT<line INT64, column INT64, filename STRING, ...>`. A `SET` prints it whole: \
    `SET @@error.stack_trace = 1; SELECT 1` is `Query error: Cannot coerce expression 1 to type \
    ARRAY<STRUCT<line INT64, column INT64, filename STRING, location STRING>> at [1:27]`. \
    bigquerytest-503519, real queries 2026-08-11 (a `SET` is not settled by a dry run).";

#[test]
fn the_elided_type_is_closed_field_by_field() {
    let listing = |ty: &str| {
        format!(
            "No matching signature for operator = for argument types: {ty}, STRUCT<INT64>\n  \
             Signature: T1 = T1\n    Unable to find common supertype for templated argument \
             <T1>\n      Input types for <T1>: {{{ty}, STRUCT<INT64>}} at [1:8]"
        )
    };
    for (field, ty) in [
        ("line", "INT64"),
        ("column", "INT64"),
        ("filename", "STRING"),
        ("location", "STRING"),
    ] {
        assert_service_replies_with_evidence(
            &[(
                &format!("SELECT @@error.stack_trace[OFFSET(0)].{field} = STRUCT(1)"),
                &listing(ty),
            )],
            &format!(
                "{STACK_TRACE}\nEach field read off the same deliberate mismatch the rest of \
                      this file's types were, dry runs 2026-08-11."
            ),
        );
    }
}

#[test]
fn a_field_the_stack_trace_struct_lacks_is_an_analysis_error_not_a_frontier() {
    assert_analysis_error(&["SELECT @@error.stack_trace[OFFSET(0)].nosuchfield"]);
}

#[test]
fn a_system_variable_may_not_be_read_from_a_stored_body() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE VIEW d.v AS SELECT @@project_id AS p",
                "Invalid reference to system variable @@project_id",
            ),
            (
                "CREATE OR REPLACE VIEW d.v AS SELECT (SELECT @@dataset_id) AS p",
                "Invalid reference to system variable @@dataset_id",
            ),
            (
                "CREATE FUNCTION d.f() AS (@@dataset_id)",
                "Invalid reference to system variable @@dataset_id",
            ),
            (
                "CREATE TABLE FUNCTION d.tf() AS (SELECT @@dataset_id AS d)",
                "Invalid reference to system variable @@dataset_id",
            ),
        ],
        "Unpositioned, so BigQuery's own post-resolver validator rather than a GoogleSQL \
         resolver gate. bigquerytest-503519, dry runs 2026-08-10.",
    );
}

#[test]
fn a_temporary_function_names_itself_where_a_persistent_one_does_not() {
    assert_service_replies_with_evidence(
        &[(
            "CREATE TEMP FUNCTION f_sv3() AS (@@dataset_id)",
            "Invalid reference to system variable @@dataset_id; in function f_sv3",
        )],
        "Measured as a script, because the service refuses a lone one first (`CREATE TEMPORARY \
         FUNCTION statements must be followed by an actual query.`): `CREATE TEMP FUNCTION \
         f_sv3() AS (@@dataset_id); SELECT 1` answers this, where the persistent `CREATE FUNCTION \
         sq_scratch.f_sv() AS (@@dataset_id)` answers the bare sentence. bigquerytest-503519, dry \
         runs 2026-08-10.",
    );
}

#[test]
fn a_statement_that_stores_no_body_takes_a_system_variable() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE TABLE d.t AS SELECT @@dataset_id AS d",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE TABLE d.t2 (x STRING) OPTIONS(description=@@dataset_id)",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        "The refusal above is as wide as a *stored body* and no wider. bigquerytest-503519, \
         dry runs 2026-08-10.",
    );
}

#[test]
fn the_target_of_a_set_is_not_this_analyzer_s_to_check() {
    assert_unsupported(&[
        "SET @@nosuchvar = 1",
        "SET @@dataset_id = 1",
        "SET @@time_zone = 'Nowhere/Nothing'",
        "SET @@project_id = 'p'",
    ]);
}
