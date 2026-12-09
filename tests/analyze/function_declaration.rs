use super::{ACCEPTED, assert_outcomes, assert_unsupported, catalog, rejected, resolved_with};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, AnalyzeOptions, resolved as r};

#[test]
fn each_function_declaration_error_is_reported_at_its_position() {
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.f(x INT64)",
            "Function must specify LANGUAGE or have a SQL body in parentheses at [1:1]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64) RETURNS STRING AS (x + 1)",
            "Function declared to return STRING but the function body produces incompatible \
             type INT64 at [1:58]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64, x INT64) AS (x)",
            "Duplicate argument name x at [1:39]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(INT64) AS (1)",
            "Parameters in function declarations must include both name and type at [1:30]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64) LANGUAGE js AS (x)",
            "Function cannot specify a LANGUAGE and include a SQL body at [1:1]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64) LANGUAGE js",
            "Non-SQL functions must specify a return type at [1:1]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64) RETURNS INT64 LANGUAGE sql AS (x)",
            "Function cannot specify a LANGUAGE and include a SQL body at [1:1]",
        ),
        (
            "CREATE PUBLIC FUNCTION sq_scratch.f(x INT64) AS (x)",
            "CREATE FUNCTION with PUBLIC or PRIVATE modifiers is not supported at [1:1]",
        ),
        (
            "CREATE OR REPLACE FUNCTION IF NOT EXISTS sq_scratch.f(x INT64) AS (x)",
            "CREATE FUNCTION cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x ANY TABLE) AS (1)",
            "TABLE parameters are not allowed in CREATE FUNCTION statement at [1:30]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x ANY PROTO) AS (x)",
            "Templated arguments other than ANY TYPE or ANY TABLE in function declarations are \
             not supported yet at [1:32]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(s STRING AS t) AS (s)",
            "Non-templated arguments in function declarations do not support type aliases \
             at [1:39]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(b NUMERIC(10, 2)) RETURNS INT64 AS (1)",
            "Parameterized types are not supported in function arguments at [1:39]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(b NUMERIC) RETURNS NUMERIC(10, 2) AS (b)",
            "Parameterized types are not supported in function signatures at [1:56]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(s STRING COLLATE 'und:ci') AS (s)",
            "Type with collation name is not supported in function arguments at [1:39]",
        ),
        (
            "CREATE FUNCTION sq_scratch.f(x INT64) AS (@p)",
            "Query parameter is not allowed in the body of SQL function 'sq_scratch.f': @p \
             at [1:43]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(s STRING AS t) RETURNS TABLE<x STRING> AS \
             SELECT s AS x",
            "Non-templated arguments in function declarations do not support type aliases \
             at [1:46]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) RETURNS TABLE<c INT64> AS SELECT n AS d",
            "Required column name c not returned from SQL body of CREATE TABLE FUNCTION \
             statement at [1:1]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) RETURNS TABLE<c INT64> AS SELECT n AS \
             c, n AS c",
            "Required column name c returned multiple times from SQL body of CREATE TABLE \
             FUNCTION statement at [1:1]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) AS SELECT n + 1",
            "Table-valued function SQL body without a RETURNS TABLE clause is missing one or \
             more explicit output column names at [1:49]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) RETURNS TABLE<INT64, INT64> AS \
             SELECT n, n",
            "Invalid table-valued function output schema: each column requires a name, unless \
             there is exactly one unnamed column, in which case the function returns a value \
             table at [1:54]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(t TABLE<INT64, INT64>) AS SELECT 1 AS c",
            "Invalid table argument for table-valued function: each column requires a name, \
             unless there is exactly one unnamed column, in which case the function argument \
             is a value table at [1:39]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) LANGUAGE js",
            "TVF whose language is js must specify a return type; only REMOTE TVF and SQL TVF \
             can omit return type at [1:1]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) LANGUAGE sql AS SELECT n AS c",
            "To write SQL table-valued functions, omit the LANGUAGE clause and write the \
             function body using 'AS SELECT ...' at [1:55]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) LANGUAGE js AS SELECT n AS c",
            "Function cannot specify a LANGUAGE and include a SQL body at [1:1]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.tf(n INT64) AS \"body\"",
            "Function cannot specify a literal string body without a LANGUAGE at [1:1]",
        ),
    ]);
}

#[test]
fn a_remote_function_declaration_is_unsupported() {
    assert_unsupported(&["CREATE FUNCTION f(x INT64) RETURNS INT64 REMOTE WITH CONNECTION c"]);
}

#[test]
fn a_function_parameter_default_is_refused() {
    assert_outcomes(&[
        (
            "CREATE FUNCTION f(x INT64 DEFAULT 1) AS (x)",
            "Function arguments with DEFAULT values are not supported at [1:35]",
        ),
        (
            "CREATE FUNCTION f(x ANY TYPE DEFAULT 1) AS (x)",
            "Function arguments with DEFAULT values are not supported at [1:38]",
        ),
        (
            "CREATE TABLE FUNCTION f(x INT64 DEFAULT 1) AS SELECT x",
            "Function arguments with DEFAULT values are not supported at [1:41]",
        ),
    ]);
}

#[test]
fn a_function_typed_parameter_is_refused_at_its_type_naming_the_routine_kind() {
    // Measured 2026-12-09 by dry runs: the refusal precedes the types the function type names
    // and every later parameter. Only a parameter's own type gets it; a returned or nested
    // function type answers `FUNCTION type not supported`.
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.zz_ff2(f FUNCTION<()->INT64>) AS (false)",
            "Function-typed arguments in UDFs are not supported at [1:37]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff3(f FUNCTION<MissingType->INT64>) AS (1)",
            "Function-typed arguments in UDFs are not supported at [1:37]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff6(f FUNCTION<INT64->INT64>, x MissingType) AS (1)",
            "Function-typed arguments in UDFs are not supported at [1:37]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff4(x MissingType, f FUNCTION<INT64->INT64>) AS (1)",
            "Type not found: MissingType at [1:37]",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.zz_af(val INT64, f FUNCTION<INT64 -> INT64> \
             NOT AGGREGATE) AS (SUM(val))",
            "Function-typed arguments in UDFs are not supported at [1:57]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tff(f FUNCTION<INT64->INT64>) AS (SELECT 1 AS y)",
            "Function-typed arguments in UDFs are not supported at [1:43]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_pf(f FUNCTION<INT64 -> INT64>) BEGIN END",
            "Function-typed arguments are not supported in procedures at [1:37]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff() RETURNS FUNCTION<INT64->INT64> AS (NULL)",
            "FUNCTION type not supported at [1:44]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff5(x ARRAY<FUNCTION<INT64->INT64>>) AS (1)",
            "FUNCTION type not supported at [1:43]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tf(t TABLE<f FUNCTION<INT64->INT64>>) AS \
             (SELECT 1 AS y)",
            "FUNCTION type not supported at [1:50]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tfr() RETURNS TABLE<f FUNCTION<INT64->INT64>> \
             AS (SELECT 1 AS f)",
            "FUNCTION type not supported at [1:59]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_fa(x ARRAY<FUNCTION<MissingType->INT64>>) AS (1)",
            "FUNCTION type not supported at [1:42]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_fs(x STRUCT<a MissingType, f FUNCTION<INT64->INT64>>) \
             AS (1)",
            "Type not found: MissingType at [1:45]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_fd(f FUNCTION<INT64->INT64> DEFAULT NULL) AS (1)",
            "Function arguments with DEFAULT values are not supported at [1:67]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_pf3(OUT f FUNCTION<INT64 -> INT64>) BEGIN END",
            "Function-typed arguments are not supported in procedures at [1:42]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_pf2(x MissingType, f FUNCTION<INT64 -> INT64>) \
             BEGIN END",
            "Type not found: MissingType at [1:38]",
        ),
    ]);
}

#[test]
fn a_map_type_in_a_routine_signature_is_refused_after_the_types_it_names() {
    // Measured 2026-12-09 by dry runs, for each routine kind and both directions of a
    // signature.
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.zz_mf(x MAP<STRING, INT64>) AS (1)",
            "MAP datatype is not supported at [1:36]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mf2() RETURNS MAP<STRING, INT64> AS (NULL)",
            "MAP datatype is not supported at [1:45]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mf4(x ARRAY<MAP<STRING, INT64>>) AS (1)",
            "MAP datatype is not supported at [1:43]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mf3(x MAP<STRING, MissingType>) AS (1)",
            "Type not found: MissingType at [1:49]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_jm(x MAP<STRING, INT64>) RETURNS INT64 LANGUAGE js \
             AS \"return 1\"",
            "MAP datatype is not supported at [1:36]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff8(m MAP<STRING, INT64>, f FUNCTION<INT64->INT64>) \
             AS (1)",
            "MAP datatype is not supported at [1:37]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ff7(f FUNCTION<INT64->INT64>, m MAP<STRING, INT64>) \
             AS (1)",
            "Function-typed arguments in UDFs are not supported at [1:37]",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.zz_am(m MAP<STRING, INT64>) AS (COUNT(*))",
            "MAP datatype is not supported at [1:46]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_pm(m MAP<STRING, INT64>) BEGIN END",
            "MAP datatype is not supported at [1:37]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tm(m MAP<STRING, INT64>) AS (SELECT 1 AS y)",
            "MAP datatype is not supported at [1:42]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tt(t TABLE<m MAP<STRING, INT64>>) AS \
             (SELECT 1 AS y)",
            "MAP datatype is not supported at [1:50]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_tr() RETURNS TABLE<m MAP<STRING, INT64>> AS \
             (SELECT NULL AS m)",
            "MAP datatype is not supported at [1:58]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mr() RETURNS MAP<STRING, MissingType> AS (NULL)",
            "Type not found: MissingType at [1:56]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mk(x MAP<GEOGRAPHY, INT64>) AS (1)",
            "MAP datatype is not supported at [1:36]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mc(x MAP<STRING, INT64> COLLATE 'und:ci') AS (1)",
            "Collation is not supported on MAP or its key and value types at [1:55]",
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_mp(x MAP<STRING(10), INT64>) AS (1)",
            "Parameterized types are not supported in function arguments at [1:46]",
        ),
    ]);
}

#[test]
fn a_table_signature_naming_a_column_twice_is_unsupported() {
    assert_unsupported(&[
        "CREATE TABLE FUNCTION tf(t TABLE<a INT64, a INT64>) AS SELECT 1 AS c",
        "CREATE TABLE FUNCTION tf() RETURNS TABLE<a INT64, a INT64> AS SELECT 1 AS a, 2 AS b",
    ]);
}

#[test]
fn a_language_procedure_needs_a_spark_language_and_an_engine_option() {
    // Measured 2026-12-05: an unsupported language answers at LANGUAGE ahead of every option;
    // a missing engine answers after option names and types and ahead of the Spark options.
    const MISSING_PYTHON: &str = "Missing engine option for language PYTHON at [1:1]";
    assert_outcomes(&[
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE python AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE `python` AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE python",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE Java AS 'x'",
            "Missing engine option for language JAVA at [1:1]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE scala AS 'x'",
            "Missing engine option for language SCALA at [1:1]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x ANY TYPE) LANGUAGE python AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (engine = NULL) LANGUAGE python AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (strict_mode = false) \
             LANGUAGE python AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (main_file_uri = 'gs://x/y.py') \
             LANGUAGE python AS 'x'",
            MISSING_PYTHON,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (foo = 1) LANGUAGE python AS 'x'",
            "Unknown option: foo at [1:45]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE js AS 'x'",
            "CREATE PROCEDURE does not support js at [1:36]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE js",
            "CREATE PROCEDURE does not support js at [1:36]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE javascript AS 'x'",
            "CREATE PROCEDURE does not support javascript at [1:36]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() LANGUAGE /* c */ js AS 'x'",
            "CREATE PROCEDURE does not support js at [1:36]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (foo = 1) LANGUAGE js AS 'x'",
            "CREATE PROCEDURE does not support js at [1:54]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p() OPTIONS (description = 1) LANGUAGE js AS 'x'",
            "CREATE PROCEDURE does not support js at [1:62]",
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x INT64) LANGUAGE foo AS 'x'",
            "CREATE PROCEDURE does not support foo at [1:43]",
        ),
    ]);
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

#[test]
fn a_with_connection_procedure_is_unsupported() {
    assert_unsupported(&["CREATE PROCEDURE p() WITH CONNECTION sq_scratch.conn LANGUAGE python"]);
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
    assert_outcomes(&[
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x ANY TYPE) OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'",
            foo,
        ),
        (
            "CREATE PROCEDURE sq_scratch.zz_p(x INT64, x INT64) OPTIONS (engine = 'FOO') LANGUAGE python AS 'x'",
            "Duplicate argument name x at [1:43]",
        ),
    ]);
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
    assert_outcomes(&[(procedure("OPTIONS (main_class = NULL) BEGIN END"), ACCEPTED)]);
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
    // An option value check of its own answers first, which this analyzer does not model:
    // BigQuery reports the runtime version, a URI, the Java procedure's Python files or the main
    // class's JAR files, or else the missing connection.
    assert_unsupported(&[
        &procedure("OPTIONS (engine = 'SPARK', runtime_version = '1.1') LANGUAGE python AS 'x'"),
        &procedure("OPTIONS (engine = 'SPARK', runtime_version = 'nope') LANGUAGE python AS 'x'"),
        &procedure("OPTIONS (engine = 'SPARK', py_file_uris = ['w']) LANGUAGE python AS 'x'"),
        &procedure("OPTIONS (engine = 'SPARK', py_file_uris = []) LANGUAGE python AS 'x'"),
        &procedure("OPTIONS (engine = 'SPARK', main_file_uri = '') LANGUAGE python"),
        &procedure("OPTIONS (engine = 'SPARK', main_class = '') LANGUAGE scala"),
        &procedure("OPTIONS (engine = 'SPARK', py_file_uris = ['w']) LANGUAGE java"),
        &procedure("OPTIONS (engine = 'SPARK', main_file_uri = 'gs://x/y.jar') LANGUAGE scala"),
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

#[test]
fn an_aggregate_argument_outside_an_aggregate_is_refused() {
    // The check runs over the resolved body, so a resolution failure answers first.
    assert_outcomes(&[
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x)",
            "Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE at [1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64, y INT64 NOT AGGREGATE) AS (y + SUM(x) + x)",
            "Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE at [1:80]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS ((SELECT SUM(x) FROM UNNEST([1,2])))",
            "Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE at [1:56]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(`a b` INT64) AS (`a b`)",
            "Function argument `a b` cannot be referenced outside aggregate function \
                 calls unless marked as NOT AGGREGATE at [1:48]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x + nosuchfunc(1))",
            "Function not found: nosuchfunc at [1:48]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x + y)",
            "Unrecognized name: y at [1:48]",
        ),
    ]);
}

#[test]
fn an_aggregate_function_body_refuses_what_it_cannot_represent() {
    assert_outcomes(&[
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (GROUPING(x))",
            "GROUPING function is not supported in SQL function body. at [1:1]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (ARRAY_AGG(x ORDER BY x))",
            "Function body with aggregate functions with ORDER BY not currently supported at [1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (SUM(x) OVER ())",
            "Analytic function not allowed in SQL function body at [1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (SUM(SUM(x)))",
            "Multi-level aggregation requires the enclosing aggregate function to have \
                 one or more GROUP BY modifiers. at [1:44]",
        ),
        (
            "CREATE FUNCTION f() AS (COUNT(*))",
            "Aggregate function COUNT(*) not allowed in SQL function body for \
                 non-AGGREGATE function at [1:25]",
        ),
        (
            "CREATE FUNCTION f(x INT64) AS (SUM(x) OVER ())",
            "Analytic function not allowed in SQL function body for non-AGGREGATE \
                 function at [1:32]",
        ),
        (
            "CREATE FUNCTION f(x INT64 NOT AGGREGATE) AS (x)",
            "Parameters can only be marked NOT AGGREGATE in functions created with \
                 CREATE AGGREGATE FUNCTION at [1:19]",
        ),
    ]);
}

#[test]
fn only_sql_and_js_are_routine_languages() {
    // The language check is case-sensitive. A scalar function meets it after its option values,
    // an aggregate or table function before them, and every kind after an unknown option name.
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js AS 'return 1'",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE `js` AS 'return 1'",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE JS AS 'return 1'",
            "Language \"JS\" is unsupported",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE javascript AS 'return 1'",
            "Language \"javascript\" is unsupported",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE PYTHON AS 'return 1'",
            "Language \"PYTHON\" is unsupported",
        ),
        (
            "CREATE OR REPLACE FUNCTION sq_scratch.f(x ANY TYPE) RETURNS STRING LANGUAGE foo \
                 AS 'return 1'",
            "Language \"foo\" is unsupported",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE foo \
                 OPTIONS(data_governance_type = 'x') AS 'return 1'",
            "'x' is not a valid value; failed to set 'data_governance_type' in function \
                 OPTIONS",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE foo \
                 OPTIONS(description = GENERATE_UUID()) AS 'return 1'",
            "Found unsupported function call 'GENERATE_UUID'; failed to evaluate \
                 'description' in function OPTIONS",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE foo OPTIONS(zz = 1) \
                 AS 'return 1'",
            "Unknown option: zz at [1:68]",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.f(x INT64) RETURNS INT64 LANGUAGE JS \
                 AS 'return 1'",
            "CREATE AGGREGATE FUNCTION with language JS is not supported",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.f(x INT64) RETURNS INT64 LANGUAGE python \
                 AS 'return 1'",
            "CREATE AGGREGATE FUNCTION with language python is not supported",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.f(x INT64) RETURNS INT64 LANGUAGE foo \
                 OPTIONS(description = GENERATE_UUID()) AS 'return 1'",
            "CREATE AGGREGATE FUNCTION with language foo is not supported",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.f(x INT64) RETURNS INT64 LANGUAGE foo \
                 OPTIONS(zz = 1) AS 'return 1'",
            "Unknown option: zz at [1:84]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<a INT64> LANGUAGE js \
                 AS 'return 1'",
            "Language \"js\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<a INT64> LANGUAGE remote \
                 AS 'return 1'",
            "Language \"remote\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<a INT64> LANGUAGE foo \
                 OPTIONS(description = GENERATE_UUID()) AS 'return 1'",
            "Language \"foo\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<a INT64> LANGUAGE foo \
                 OPTIONS(zz = 1) AS 'return 1'",
            "Unknown option: zz at [1:82]",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<x STRING> LANGUAGE testlang",
            "Language \"testlang\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() LANGUAGE REMOTE",
            "Language \"REMOTE\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() LANGUAGE REMOTE AS 'blah blah blah'",
            "Language \"REMOTE\" is unsupported",
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.f() RETURNS TABLE<x INT64, y STRING> LANGUAGE \
                 REMOTE",
            "Language \"REMOTE\" is unsupported",
        ),
        (
            "CREATE AGGREGATE FUNCTION sq_scratch.agg(x STRING) RETURNS BYTES LANGUAGE java \
                 AS \"\"\"test program\"\"\"",
            "CREATE AGGREGATE FUNCTION with language java is not supported",
        ),
    ]);
}

#[test]
fn a_python_or_remote_function_is_unsupported() {
    assert_unsupported(&[
        "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE python AS 'return 1'",
        "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE python \
         OPTIONS(entry_point = 'x', runtime_version = 'python-3.11') AS 'return 1'",
        "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE remote AS 'return 1'",
    ]);
}

#[test]
fn a_sql_function_takes_only_a_null_or_empty_library() {
    assert_outcomes(&[
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = NULL) AS ('x')",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS INT64)) AS ('x')",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS STRING)) AS ('x')",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS ARRAY<STRING>)) AS ('x')",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = ARRAY<STRING>[]) AS ('x')",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = ['a']) AS ('x')",
            "Invalid library option for language SQL",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = []) AS ('x')",
            "Expected STRING or ARRAY<STRING>; got ARRAY<INT64>; failed to set 'library' in \
                 function OPTIONS",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js \
                 OPTIONS(library = CAST(NULL AS INT64)) AS 'return 1'",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js \
                 OPTIONS(library = CONCAT('a', 'b')) AS 'return 1'",
            ACCEPTED,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE JS \
                 OPTIONS(library = NULL) AS 'return 1'",
            "Language \"JS\" is unsupported",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE JS \
                 OPTIONS(library = 1) AS 'return 1'",
            "Expected STRING or ARRAY<STRING>; got INT64; failed to set 'library' in \
                 function OPTIONS",
        ),
    ]);
    assert_unsupported(&[
        "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = IF(true, NULL, 'x')) \
         AS ('x')",
        "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = CONCAT('a', 'b')) \
         AS ('x')",
    ]);
}

#[test]
fn a_js_or_python_library_is_typed_while_the_options_resolve() {
    let js = |options: &str| {
        format!(
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js OPTIONS({options}) AS 'return 1'"
        )
    };
    let mistyped = |ty: &str, at: &str| {
        format!(
            "Expected STRING or ARRAY<STRING>; got {ty}; failed to set 'library' in OPTIONS() at [1:{at}]"
        )
    };
    // A mistyped library is refused at its name before any other option is coerced or counted.
    assert_outcomes(&[
        (js("library = 1"), mistyped("INT64", "67").as_str()),
        (js("LIBRARY = 1"), mistyped("INT64", "67").as_str()),
        (js("library = [1]"), mistyped("ARRAY<INT64>", "67").as_str()),
        (js("library = []"), mistyped("ARRAY<INT64>", "67").as_str()),
        (
            js("library = [NULL]"),
            mistyped("ARRAY<INT64>", "67").as_str(),
        ),
        (js("library = 1.5"), mistyped("FLOAT64", "67").as_str()),
        (js("library = b'x'"), mistyped("BYTES", "67").as_str()),
        (
            js("library = 1, description = 1"),
            mistyped("INT64", "67").as_str(),
        ),
        (
            js("description = 1, library = 1"),
            mistyped("INT64", "84").as_str(),
        ),
        (
            js("library = 'x', library = 1"),
            mistyped("INT64", "82").as_str(),
        ),
        (js("library = CAST(NULL AS INT64)"), ACCEPTED),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js".to_string(),
            "Empty definition body",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js AS ''".to_string(),
            ACCEPTED,
        ),
    ]);
}
