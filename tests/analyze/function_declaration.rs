use super::{
    ACCEPTED_OUTRIGHT, assert_service_replies, assert_unsupported, assert_upstream_replies,
    resolved_with,
};
use bigquerysql::AnalyzeOptions;

#[test]
fn each_function_declaration_gate_answers_at_its_position() {
    assert_service_replies(&[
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
    assert_upstream_replies(&[
        (
            "CREATE FUNCTION f(x INT64 DEFAULT 1) AS (x)",
            "ERROR: Function arguments with DEFAULT values are not supported [at 1:35]",
        ),
        (
            "CREATE FUNCTION f(x ANY TYPE DEFAULT 1) AS (x)",
            "ERROR: Function arguments with DEFAULT values are not supported [at 1:38]",
        ),
        (
            "CREATE TABLE FUNCTION f(x INT64 DEFAULT 1) AS SELECT x",
            "ERROR: Function arguments with DEFAULT values are not supported [at 1:41]",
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
    assert_service_replies(&[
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

#[test]
fn an_aggregate_argument_outside_an_aggregate_is_refused() {
    // The check runs over the resolved body, so a resolution failure answers first.
    assert_upstream_replies(&[
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x)",
            "ERROR: Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE [at 1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64, y INT64 NOT AGGREGATE) AS (y + SUM(x) + x)",
            "ERROR: Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE [at 1:80]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS ((SELECT SUM(x) FROM UNNEST([1,2])))",
            "ERROR: Function argument x cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE [at 1:56]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(`a b` INT64) AS (`a b`)",
            "ERROR: Function argument `a b` cannot be referenced outside aggregate function \
                 calls unless marked as NOT AGGREGATE [at 1:48]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x + nosuchfunc(1))",
            "ERROR: Function not found: nosuchfunc [at 1:48]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (x + y)",
            "ERROR: Unrecognized name: y [at 1:48]",
        ),
    ]);
}

#[test]
fn an_aggregate_function_body_refuses_what_it_cannot_represent() {
    assert_upstream_replies(&[
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (GROUPING(x))",
            "ERROR: GROUPING function is not supported in SQL function body. [at 1:1]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (ARRAY_AGG(x ORDER BY x))",
            "ERROR: Function body with aggregate functions with ORDER BY not currently supported \
                 [at 1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (SUM(x) OVER ())",
            "ERROR: Analytic function not allowed in SQL function body [at 1:44]",
        ),
        (
            "CREATE AGGREGATE FUNCTION agg(x INT64) AS (SUM(SUM(x)))",
            "ERROR: Multi-level aggregation requires the enclosing aggregate function to have \
                 one or more GROUP BY modifiers. [at 1:44]",
        ),
        (
            "CREATE FUNCTION f() AS (COUNT(*))",
            "ERROR: Aggregate function COUNT(*) not allowed in SQL function body for \
                 non-AGGREGATE function [at 1:25]",
        ),
        (
            "CREATE FUNCTION f(x INT64) AS (SUM(x) OVER ())",
            "ERROR: Analytic function not allowed in SQL function body for non-AGGREGATE \
                 function [at 1:32]",
        ),
        (
            "CREATE FUNCTION f(x INT64 NOT AGGREGATE) AS (x)",
            "ERROR: Parameters can only be marked NOT AGGREGATE in functions created with \
                 CREATE AGGREGATE FUNCTION [at 1:19]",
        ),
    ]);
}

#[test]
fn only_sql_and_js_are_routine_languages() {
    // The language check is case-sensitive. A scalar function meets it after its option values,
    // an aggregate or table function before them, and every kind after an unknown option name.
    assert_service_replies(&[
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js AS 'return 1'",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE `js` AS 'return 1'",
            ACCEPTED_OUTRIGHT,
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
    assert_service_replies(&[
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING OPTIONS(library = NULL) AS ('x')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS INT64)) AS ('x')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS STRING)) AS ('x')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = CAST(NULL AS ARRAY<STRING>)) AS ('x')",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING \
                 OPTIONS(library = ARRAY<STRING>[]) AS ('x')",
            ACCEPTED_OUTRIGHT,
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
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js \
                 OPTIONS(library = CONCAT('a', 'b')) AS 'return 1'",
            ACCEPTED_OUTRIGHT,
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
    assert_service_replies(&[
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
        (js("library = CAST(NULL AS INT64)"), ACCEPTED_OUTRIGHT),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js".to_string(),
            "Empty definition body",
        ),
        (
            "CREATE FUNCTION sq_scratch.f() RETURNS STRING LANGUAGE js AS ''".to_string(),
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}
