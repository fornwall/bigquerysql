use super::{catalog, tree, tree_with};
use bigquerysql::{AnalyzeOptions, resolved as r};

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
        "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'",
        "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (engine = 'SPARK') LANGUAGE python AS 'x'",
        "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (engine = 'SPARK') LANGUAGE scala AS 'x'",
        "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (archive_uris = ['w'], engine = 'SPARK') BEGIN END",
        "CREATE PROCEDURE p(x ANY STRING) OPTIONS (strict_mode = false) BEGIN END",
    ] {
        let parsed = bigquerysql::parse(sql).unwrap();
        let analysis = bigquerysql::analyze_with(sql, &catalog(), &options).unwrap();
        let (
            bigquerysql::ast::StatementKind::CreateProcedure(create),
            r::Statement::CreateProcedure(resolved),
        ) = (&parsed.kind, analysis.statement())
        else {
            panic!("`{sql}` is not a CREATE PROCEDURE");
        };
        let deferred = bigquerysql::service::validate_procedure_options(
            create,
            sql,
            resolved,
            &catalog(),
            &options,
        )
        .unwrap_err();
        let analyzed = tree(&catalog(), sql).unwrap_err();
        assert_eq!(
            (deferred.kind(), deferred.to_string()),
            (analyzed.kind(), analyzed.to_string()),
            "for `{sql}`"
        );
    }
}
