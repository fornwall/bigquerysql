use super::{assert_outcomes, catalog, rejected, resolved_with};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, AnalyzeOptions, resolved as r};

#[test]
fn a_language_procedure_needs_a_spark_language_and_an_engine_option() {
    // Deferred option checks leave the engine to `service::validate_procedure_options`.
    let tree = resolved_with(
        "CREATE OR REPLACE PROCEDURE p() EXTERNAL SECURITY INVOKER LANGUAGE python \
         AS \"print(1)\"",
        &AnalyzeOptions::default().with_deferred_procedure_options(true),
    );
    assert!(
        tree.contains(
            "  language: python\n  code: print(1)\n  external_security: SQL_SECURITY_INVOKER\n"
        ),
        "{tree}"
    );
}

/// Pins refusals BigQuery reports as `Invalid value: <sentence> at [1:1]`; the caller adds the
/// prefix and the statement's position, as for every invalid option value.
#[track_caller]
fn assert_invalid_values(cases: &[(&str, &str)]) {
    for (sql, sentence) in cases {
        let error = rejected(sql);
        assert_eq!(
            (error.kind(), error.span(), error.message()),
            (
                ErrorKind::Analysis(AnalysisKind::InvalidOptionValue),
                None,
                *sentence
            ),
            "for `{sql}`"
        );
    }
}

const P: &str = "CREATE PROCEDURE sq_scratch.zz_p()";

fn procedure(rest: &str) -> String {
    format!("{P} {rest}")
}

#[test]
fn procedure_options_are_read_then_set_one_by_one_in_written_order() {
    // Measured 2026-12-06: names and types answer first, at their position, then each option is
    // set in written order: a repeat, a value that is not a constant, and a value the option does
    // not take, such as an engine other than Spark in any case or a NULL strict_mode or
    // runtime_version, answer at the statement.
    let foo = "'FOO' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]";
    let repeated =
        |name: &str| format!("'{name}' is specified more than once in procedure OPTIONS at [1:1]");
    let not_constant = |name: &str| {
        format!(
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate '{name}' in procedure OPTIONS at [1:1]"
        )
    };
    let null = |name: &str, written: &str| {
        format!(
            "NULL is not allowed for {name}; failed to set '{written}' in procedure OPTIONS at [1:1]"
        )
    };
    let cases = [
        ("OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = 'FOO') LANGUAGE scala", foo.to_string()),
        ("OPTIONS (engine = r'FOO') LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = FOO) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = CAST('FOO' AS STRING)) LANGUAGE python AS 'x'", foo.to_string()),
        (
            "OPTIONS (engine = '') LANGUAGE python AS 'x'",
            "'' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]".into(),
        ),
        (
            "OPTIONS (engine = ' SPARK') LANGUAGE python AS 'x'",
            "' SPARK' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]"
                .into(),
        ),
        (
            "OPTIONS (engine = 'ſpark') LANGUAGE python AS 'x'",
            "'ſpark' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]"
                .into(),
        ),
        (
            "OPTIONS (ENGINE = 'FOO') LANGUAGE python",
            "'FOO' is not a valid value; failed to set 'ENGINE' in procedure OPTIONS at [1:1]".into(),
        ),
        (
            "OPTIONS (Engine = 'FOO') BEGIN END",
            "'FOO' is not a valid value; failed to set 'Engine' in procedure OPTIONS at [1:1]".into(),
        ),
        (
            "OPTIONS (engine = '') BEGIN END",
            "'' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]".into(),
        ),
        ("OPTIONS (runtime_version = '1.1', engine = 'FOO') LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (runtime_version = '1.1', engine = 'x') BEGIN END", "'x' is not a valid value; failed to set 'engine' in procedure OPTIONS at [1:1]".into()),
        ("OPTIONS (engine = 'FOO', engine = 'BAR') LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = 'FOO', engine = NULL) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = 'SPARK', engine = 'FOO') LANGUAGE python AS 'x'", repeated("engine")),
        ("OPTIONS (engine = NULL, engine = 'FOO') LANGUAGE python AS 'x'", repeated("engine")),
        ("OPTIONS (engine = 'SPARK', engine = 'SPARK') LANGUAGE scala AS 'x'", repeated("engine")),
        ("OPTIONS (engine = 'FOO', description = (SELECT 'x')) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = 'FOO', description = (SELECT 'x')) BEGIN END", foo.to_string()),
        ("OPTIONS (description = (SELECT 'x'), engine = 'FOO') BEGIN END", not_constant("description")),
        ("OPTIONS (engine = (SELECT 'FOO')) LANGUAGE python AS 'x'", not_constant("engine")),
        ("OPTIONS (engine = 'FOO', engine = (SELECT 'x')) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (description = 'a', description = 'b', engine = 'FOO') BEGIN END", repeated("description")),
        ("OPTIONS (engine = 'FOO', description = 'a', description = 'b') BEGIN END", foo.to_string()),
        ("OPTIONS (description = 'a', engine = 'FOO', description = 'b') BEGIN END", foo.to_string()),
        ("OPTIONS (description = 'a', description = (SELECT 'x')) LANGUAGE python AS 'x'", repeated("description")),
        (
            "OPTIONS (description = 'a', description = 'b', main_class = (SELECT 'x')) \
             LANGUAGE python AS 'x'",
            repeated("description"),
        ),
        (
            "OPTIONS (main_class = (SELECT 'x'), description = 'a', description = 'b') \
             LANGUAGE python AS 'x'",
            not_constant("main_class"),
        ),
        ("OPTIONS (engine = 'SPARK', description = 'a', description = 'b') LANGUAGE python AS 'x'", repeated("description")),
        ("OPTIONS (engine = 'SPARK', description = (SELECT 'x')) LANGUAGE scala AS 'x'", not_constant("description")),
        ("OPTIONS (strict_mode = NULL) LANGUAGE python AS 'x'", null("strict_mode", "strict_mode")),
        ("OPTIONS (strict_mode = NULL, engine = 'FOO') LANGUAGE python AS 'x'", null("strict_mode", "strict_mode")),
        ("OPTIONS (engine = 'SPARK', strict_mode = NULL) LANGUAGE python AS 'x'", null("strict_mode", "strict_mode")),
        ("OPTIONS (engine = 'SPARK', strict_mode = CAST(NULL AS BOOL)) LANGUAGE python AS 'x'", null("strict_mode", "strict_mode")),
        ("OPTIONS (Strict_Mode = NULL, engine = 'FOO') LANGUAGE python AS 'x'", null("strict_mode", "Strict_Mode")),
        ("OPTIONS (Strict_Mode = NULL, engine = 'FOO') BEGIN END", null("strict_mode", "Strict_Mode")),
        ("OPTIONS (engine = 'FOO', Strict_Mode = NULL) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (engine = 'FOO', Strict_Mode = NULL) BEGIN END", foo.to_string()),
        ("OPTIONS (engine = 'FOO', strict_mode = NULL) LANGUAGE python AS 'x'", foo.to_string()),
        ("OPTIONS (runtime_version = NULL) BEGIN END", null("runtime_version", "runtime_version")),
        ("OPTIONS (RUNTIME_VERSION = NULL) BEGIN END", null("runtime_version", "RUNTIME_VERSION")),
        ("OPTIONS (runtime_version = NULL) LANGUAGE python AS 'x'", null("runtime_version", "runtime_version")),
        ("OPTIONS (engine = 'SPARK', runtime_version = NULL) LANGUAGE scala AS 'x'", null("runtime_version", "runtime_version")),
        ("OPTIONS (runtime_version = NULL, engine = 'FOO') BEGIN END", null("runtime_version", "runtime_version")),
        ("OPTIONS (engine = 'FOO', runtime_version = NULL) BEGIN END", foo.to_string()),
        // Names and types answer first.
        ("OPTIONS (engine = 'FOO', nosuch = 1) LANGUAGE python AS 'x'", "Unknown option: nosuch at [1:61]".into()),
        ("OPTIONS (engine = 'FOO', nosuch = 1) BEGIN END", "Unknown option: nosuch at [1:61]".into()),
        ("OPTIONS (Strict_Mode = NULL, nosuch = 1) BEGIN END", "Unknown option: nosuch at [1:65]".into()),
        ("OPTIONS (description = (SELECT 'a'), nosuch = 1) BEGIN END", "Unknown option: nosuch at [1:73]".into()),
        ("OPTIONS (description = 'a', description = 'b', nosuch = 1) BEGIN END", "Unknown option: nosuch at [1:83]".into()),
        (
            "OPTIONS (engine = 'FOO', description = 1) LANGUAGE python AS 'x'",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:75]"
                .into(),
        ),
        (
            "OPTIONS (Strict_Mode = NULL, description = 1) BEGIN END",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:79]"
                .into(),
        ),
        (
            "OPTIONS (description = (SELECT 'a'), main_class = 1) BEGIN END",
            "Option main_class value has type INT64 which cannot be coerced to expected type \
             STRING at [1:86]"
                .into(),
        ),
        // A language procedure's strict_mode need not be written as a literal.
        (
            "OPTIONS (strict_mode = 1) LANGUAGE python AS 'x'",
            "Expected type BOOL; found INT64; failed to set 'strict_mode' in OPTIONS() at [1:59]".into(),
        ),
        (
            "OPTIONS (strict_mode = 'x') LANGUAGE python AS 'x'",
            "Expected type BOOL; found STRING; failed to set 'strict_mode' in OPTIONS() at [1:59]".into(),
        ),
        (
            "OPTIONS (engine = 'FOO', strict_mode = 1) LANGUAGE python AS 'x'",
            "Expected type BOOL; found INT64; failed to set 'strict_mode' in OPTIONS() at [1:75]".into(),
        ),
        (
            "OPTIONS (strict_mode = (SELECT true)) LANGUAGE python AS 'x'",
            "Expected constant expression but found unsupported statement or clause; failed to set \
             'strict_mode' in OPTIONS()"
                .into(),
        ),
        (
            "OPTIONS (strict_mode = @x) LANGUAGE python AS 'x'",
            "Query parameter 'x' not found; failed to set 'strict_mode' in OPTIONS() at [1:59]".into(),
        ),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(rest, reply)| (procedure(rest), reply))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(sql, reply)| (sql.as_str(), reply.as_str()))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn a_sql_procedure_refuses_spark_options_in_a_fixed_order() {
    // Measured 2026-12-06: whatever order they are written in, runtime_version, then
    // container_image, properties, main_file_uri, py_file_uris, jar_uris, file_uris,
    // archive_uris, engine and main_class. Spark names the engine in any case; NULL sets nothing.
    let invalid = |option: &str| format!("Invalid {option} option for language SQL at [1:1]");
    let cases = [
        ("engine = 'SPARK'", "engine"),
        ("engine = 'spark'", "engine"),
        ("engine = 'sPaRk'", "engine"),
        ("ENGINE = 'spark'", "engine"),
        ("main_class = 'x'", "main_class"),
        ("Main_Class = 'x'", "main_class"),
        ("Runtime_Version = '1.1'", "runtime_version"),
        ("archive_uris = ['w']", "archive_uris"),
        ("container_image = 'x'", "container_image"),
        ("file_uris = ['w']", "file_uris"),
        ("jar_uris = ['w']", "jar_uris"),
        ("main_file_uri = 'w'", "main_file_uri"),
        ("properties = [('a', 'b')]", "properties"),
        ("py_file_uris = ['w']", "py_file_uris"),
        (
            "runtime_version = '1.1', engine = 'SPARK'",
            "runtime_version",
        ),
        (
            "engine = 'SPARK', runtime_version = '1.1'",
            "runtime_version",
        ),
        ("main_class = 'x', engine = 'SPARK'", "engine"),
        ("archive_uris = ['w'], engine = 'SPARK'", "archive_uris"),
        ("archive_uris = ['w'], main_class = 'x'", "archive_uris"),
        ("main_class = 'x', jar_uris = ['w']", "jar_uris"),
        ("file_uris = ['w'], archive_uris = ['w']", "file_uris"),
        ("jar_uris = ['w'], file_uris = ['w']", "jar_uris"),
        ("py_file_uris = ['w'], jar_uris = ['w']", "py_file_uris"),
        ("main_file_uri = 'w', py_file_uris = ['w']", "main_file_uri"),
        ("py_file_uris = ['w'], main_file_uri = 'w'", "main_file_uri"),
        (
            "properties = [('a','b')], main_file_uri = 'w'",
            "properties",
        ),
        (
            "main_file_uri = 'w', properties = [('a','b')]",
            "properties",
        ),
        ("properties = [], container_image = ''", "container_image"),
        (
            "py_file_uris = ['w'], container_image = 'x'",
            "container_image",
        ),
        (
            "container_image = 'x', runtime_version = '1.1'",
            "runtime_version",
        ),
        (
            "main_class = 'x', archive_uris = ['w'], engine = 'SPARK', runtime_version = '1.1', \
             container_image = 'x'",
            "runtime_version",
        ),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(options, refused)| {
            (
                procedure(&format!("OPTIONS ({options}) BEGIN END")),
                invalid(refused),
            )
        })
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(sql, reply)| (sql.as_str(), reply.as_str()))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn a_spark_procedure_runs_one_body_or_main_file_and_needs_a_connection() {
    // Measured 2026-12-06: after its options are set, a Java or Scala procedure runs no body and
    // exactly one main class or main file, and a Python procedure exactly one body or main file
    // and no main class; these rules answer ahead of every option value check, and the missing
    // connection after them all. An empty body is none.
    const CONNECTION: &str = "Connection is required to create a spark procedure";
    let scala_body = "Definition body is not supported for language SCALA.";
    let java_body = "Definition body is not supported for language JAVA.";
    let scala_main = "Exactly one of the main class or the main file URI must exist for language \
                      SCALA.";
    let java_main = "Exactly one of the main class or the main file URI must exist for language \
                     JAVA.";
    let python_body = "Exactly one of the definition body or the main file URI must exist for \
                       language PYTHON.";
    let main_class = "Main class cannot be set for language PYTHON.";
    let cases = [
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'spark') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = SPARK) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE `Python` AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS ' '",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS '\\n'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS r'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', strict_mode = false) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (Strict_Mode = true, engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', description = 'd') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', description = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = [('a', 'b')]) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = [('', '')]) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = []) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = 'x') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = '') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_file_uri = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK', archive_uris = NULL, jar_uris = NULL, file_uris = NULL, \
             py_file_uris = NULL) LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE Scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE scala AS \"\"\"x\"\"\"",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE scala AS ' '",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE `java` AS 'x'",
            java_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x') LANGUAGE java AS 'x'",
            java_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = NULL) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_file_uri = 'w') LANGUAGE java AS 'x'",
            java_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', jar_uris = ['x']) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', archive_uris = ['w']) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', file_uris = ['w']) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', py_file_uris = ['w']) LANGUAGE java AS 'x'",
            java_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = '') LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = [('', '')]) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', runtime_version = 'nope') LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', strict_mode = true) LANGUAGE scala AS 'x'",
            scala_body,
        ),
        ("OPTIONS (engine = 'SPARK') LANGUAGE scala", scala_main),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE scala AS ''",
            scala_main,
        ),
        ("OPTIONS (engine = 'SPARK') LANGUAGE java", java_main),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE java AS \"\"\"\"\"\"",
            java_main,
        ),
        ("OPTIONS (engine = 'Spark') LANGUAGE java", java_main),
        (
            "OPTIONS (engine = 'SPARK', strict_mode = true) LANGUAGE java",
            java_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', description = 'd') LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', jar_uris = ['w']) LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', archive_uris = ['w']) LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', file_uris = ['w']) LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = '') LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = [('', '')]) LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', runtime_version = 'nope') LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = NULL, main_file_uri = NULL) LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', main_file_uri = 'w') LANGUAGE scala",
            scala_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', main_file_uri = 'gs://x/y.jar') \
             LANGUAGE java",
            java_main,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', main_file_uri = 'w', jar_uris = ['w']) \
             LANGUAGE scala AS ''",
            scala_main,
        ),
        ("OPTIONS (engine = 'SPARK') LANGUAGE python", python_body),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS ''",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK') LANGUAGE python AS \"\"\"\"\"\"",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', description = 'd') LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x') LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', jar_uris = ['w']) LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', archive_uris = ['w']) LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', file_uris = ['w']) LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', py_file_uris = ['w']) LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', container_image = '') LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', properties = [('', '')]) LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', runtime_version = 'nope') LANGUAGE python",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_file_uri = 'gs://x/y.py') LANGUAGE python AS 'x'",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_file_uri = 'w') LANGUAGE python AS 'x'",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_file_uri = '') LANGUAGE python AS 'x'",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', main_file_uri = 'w') \
             LANGUAGE python AS 'x'",
            python_body,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x') LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = '') LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', jar_uris = ['w']) LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', archive_uris = ['w']) LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', file_uris = ['w']) LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', py_file_uris = ['w']) LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', runtime_version = 'nope') LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', container_image = '') LANGUAGE python AS 'x'",
            main_class,
        ),
        (
            "OPTIONS (engine = 'SPARK', main_class = 'x', properties = [('', '')]) LANGUAGE python AS 'x'",
            main_class,
        ),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(rest, reply)| (procedure(rest), reply))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(sql, reply)| (sql.as_str(), *reply))
        .collect();
    assert_invalid_values(&cases);
    assert_invalid_values(&[
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x ANY TYPE) OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p(OUT x INT64) OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "CREATE PROCEDURE IF NOT EXISTS sq_scratch.zz_p() OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() EXTERNAL SECURITY INVOKER OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
            CONNECTION,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x ANY TYPE) OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "CREATE OR REPLACE PROCEDURE sq_scratch.zz_p() OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'",
            scala_body,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() EXTERNAL SECURITY INVOKER OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'",
            scala_body,
        ),
    ]);
}

#[test]
fn a_deferred_procedure_option_check_reports_what_analysis_does() {
    let options = AnalyzeOptions::default().with_deferred_procedure_options(true);
    for sql in [
        procedure("OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'"),
        procedure("OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'"),
        procedure("OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'"),
        procedure("OPTIONS (archive_uris = ['w'], engine = 'SPARK') BEGIN END"),
    ] {
        let parsed = bigquerysql::parse(&sql).unwrap();
        let analysis = bigquerysql::analyze_with(&sql, &catalog(), &options).unwrap();
        let (
            bigquerysql::ast::StatementKind::CreateProcedure(create),
            r::Statement::CreateProcedure(resolved),
        ) = (&parsed.kind, analysis.statement())
        else {
            panic!("`{sql}` is not a CREATE PROCEDURE");
        };
        let deferred = bigquerysql::service::validate_procedure_options(
            create,
            &sql,
            resolved,
            &catalog(),
            &options,
        )
        .unwrap_err();
        let analyzed = rejected(&sql);
        assert_eq!(
            (deferred.kind(), deferred.to_string()),
            (analyzed.kind(), analyzed.to_string()),
            "for `{sql}`"
        );
    }
}
