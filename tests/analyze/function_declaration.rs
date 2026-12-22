use super::{catalog, tree, tree_with};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, AnalyzeOptions, resolved as r};

#[test]
fn a_language_procedure_needs_a_spark_language_and_an_engine_option() {
    // Deferred option checks leave the engine to `service::validate_procedure_options`.
    let tree = tree_with(
        &catalog(),
        &AnalyzeOptions::default().with_deferred_procedure_options(true),
        "CREATE OR REPLACE PROCEDURE p() EXTERNAL SECURITY INVOKER LANGUAGE python \
         AS \"print(1)\"",
    )
    .unwrap();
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
        let error = tree(&catalog(), sql).unwrap_err();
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
fn a_table_parameter_of_a_procedure_is_an_error_even_with_deferred_option_checks() {
    let options = AnalyzeOptions::default().with_deferred_procedure_options(true);
    for sql in [
        "CREATE PROCEDURE p(x ANY TABLE) OPTIONS (strict_mode = false) BEGIN END",
        "CREATE PROCEDURE p(x TABLE<a INT64>) LANGUAGE python AS 'x'",
    ] {
        let error = tree_with(&catalog(), &options, sql).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Argument 'x' has an unsupported type at [1:1]"
        );
    }
}

#[test]
fn a_deferred_procedure_option_check_reports_what_analysis_does() {
    let options = AnalyzeOptions::default().with_deferred_procedure_options(true);
    for sql in [
        procedure("OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'"),
        procedure("OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'"),
        procedure("OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'"),
        procedure("OPTIONS (archive_uris = ['w'], engine = 'SPARK') BEGIN END"),
        "CREATE PROCEDURE p(x ANY STRING) OPTIONS (strict_mode = false) BEGIN END".to_owned(),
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
        let analyzed = tree(&catalog(), &sql).unwrap_err();
        assert_eq!(
            (deferred.kind(), deferred.to_string()),
            (analyzed.kind(), analyzed.to_string()),
            "for `{sql}`"
        );
    }
}
