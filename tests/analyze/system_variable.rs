use super::*;

#[test]
fn system_variables_resolve_to_their_types() {
    for (name, ty) in [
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
    ] {
        let dump = resolved(&format!("SELECT @@{name}"));
        assert!(
            dump.contains(&format!("SystemVariable({name}, type={ty})")),
            "for `@@{name}`:\n{dump}"
        );
    }
}

#[test]
fn unknown_system_variables_are_unrecognized_by_their_head() {
    #[rustfmt::skip]
    assert_outcomes(&[
        ("SELECT @@nosuchvar", "Unrecognized name: @@nosuchvar at [1:8]"),
        ("SELECT @@job_id", "Unrecognized name: @@job_id at [1:8]"),
        ("SELECT @@user", "Unrecognized name: @@user at [1:8]"),
        ("SELECT @@default_dataset", "Unrecognized name: @@default_dataset at [1:8]"),
        ("SELECT @@maximum_bytes_billed", "Unrecognized name: @@maximum_bytes_billed at [1:8]"),
        // The whole path must name a variable, but the message names only its head.
        ("SELECT @@dataset_id.foo", "Unrecognized name: @@dataset_id at [1:8]"),
        ("SELECT @@error", "Unrecognized name: @@error at [1:8]"),
        ("SELECT @@script", "Unrecognized name: @@script at [1:8]"),
        ("SELECT @@script.num_bytes_billed", "Unrecognized name: @@script at [1:8]"),
        ("SELECT @@script.session_id", "Unrecognized name: @@script at [1:8]"),
        ("SELECT @@current_time", "Unrecognized name: @@`current_time` at [1:8]"),
        ("SELECT @@current_date", "Unrecognized name: @@`current_date` at [1:8]"),
        ("SELECT @@current_timestamp", "Unrecognized name: @@`current_timestamp` at [1:8]"),
    ]);
}

#[test]
fn system_variable_names_are_case_insensitive() {
    assert_outcomes(&[
        ("SELECT @@DATASET_ID", ACCEPTED),
        ("SELECT @@Dataset_Id", ACCEPTED),
        ("SELECT @@ dataset_id", ACCEPTED),
        ("SELECT @@`dataset_id`", ACCEPTED),
    ]);
}

#[test]
fn stack_trace_element_fields_have_their_types() {
    // A read elides the element type after three fields, so each field is pinned on its own.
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
        assert_outcomes(&[(
            &format!("SELECT @@error.stack_trace[OFFSET(0)].{field} = STRUCT(1)"),
            &listing(ty),
        )]);
    }
    assert_outcomes(&[(
        "SELECT @@error.stack_trace[OFFSET(0)].nosuchfield",
        "Field name nosuchfield does not exist in STRUCT<line INT64, column INT64, filename \
             STRING, ...> at [1:39]",
    )]);
}

#[test]
fn stored_bodies_cannot_read_system_variables() {
    assert_outcomes(&[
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
            "CREATE TEMP FUNCTION f_sv3() AS (@@dataset_id)",
            "Invalid reference to system variable @@dataset_id; in function f_sv3",
        ),
        (
            "CREATE TABLE FUNCTION d.tf() AS (SELECT @@dataset_id AS d)",
            "Invalid reference to system variable @@dataset_id",
        ),
        ("CREATE TABLE d.t AS SELECT @@dataset_id AS d", ACCEPTED),
        (
            "CREATE TABLE d.t2 (x STRING) OPTIONS(description=@@dataset_id)",
            ACCEPTED,
        ),
    ]);
}

#[test]
fn setting_a_system_variable_is_unsupported() {
    assert_unsupported(&[
        "SET @@nosuchvar = 1",
        "SET @@dataset_id = 1",
        "SET @@time_zone = 'Nowhere/Nothing'",
        "SET @@project_id = 'p'",
    ]);
}
