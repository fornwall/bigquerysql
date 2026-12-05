use crate::support::{assert_one_tree, assert_parse_errors, assert_parses};

#[test]
fn cycle_and_no_cycle_parse_to_one_tree() {
    assert_one_tree(
        &[
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(   CYCLE))",
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(NO CYCLE))",
        ],
        "both spellings are accepted syntax and neither is readable afterwards. Upstream's \
         debug_string prints a bare IdentityColumnInfo either way, and a dry run on \
         bigquerytest-503519 answered `Identity columns are not supported at [1:63]` to both on \
         2026-08-07. So IdentityColumnInfo carries no cycling flag, and restoring one would be a \
         field nothing reads",
    );
}

#[test]
fn every_column_schema_the_parser_accepts() {
    assert_parses(&[
        "CREATE TABLE t (a INT64, b STRING,)",
        "CREATE TABLE t (a INT64, b)",
        "CREATE TABLE t (a INT64, FOREIGN INT64)",
        "ALTER TABLE t ADD COLUMN FOREIGN",
        "CREATE TABLE t (a hidden.b)",
        "CREATE TABLE t (a options)",
        "CREATE TABLE t (a references)",
        "CREATE TABLE t (a primary)",
        "CREATE TABLE t (constraint c)",
        "CREATE TABLE t (a constraint)",
        "CREATE TABLE t (a fill, b INT64)",
        "CREATE TABLE t (a INT64, b check)",
        "create table t (a generated)",
        "create table t (a generated as (1))",
        "create table t (a generated always as (1))",
        "create table t (a generated not null)",
        "CREATE TABLE t (a AS (b + 1) )",
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(START WITH DECIMAL '1'))",
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(MAXVALUE BIGDECIMAL '2' CYCLE))",
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(MINVALUE -1.5))",
        "CREATE TABLE t (a BOOL,,)",
        "CREATE TABLE t (a BOOL,,,)",
        "CREATE TABLE t (a BOOL,, b INT64)",
        "CREATE TABLE t (a BOOL,,,, b INT64)",
        "CREATE TABLE t (a BOOL,, b INT64,, c INT64)",
        "CREATE TABLE t (a BOOL,, PRIMARY KEY(a) NOT ENFORCED)",
        "CREATE EXTERNAL TABLE t (a INT64,, b INT64) OPTIONS(x=1)",
        "CREATE MODEL m INPUT (a INT64,, b INT64) OUTPUT (c INT64,, d INT64) OPTIONS(x=1)",
        "CREATE EXTERNAL TABLE t (a INT64) WITH PARTITION COLUMNS (a INT64,, b INT64) OPTIONS(x=1)",
    ]);
    assert_parse_errors(&[
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(START WITH a))",
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(START WITH 1 + 1))",
        "CREATE TABLE t (a INT64 GENERATED AS IDENTITY(MAXVALUE 2 START WITH 1))",
        "CREATE TABLE t (, a BOOL)",
        "CREATE TABLE t (,,)",
    ]);
}

#[test]
fn every_column_schema_the_parser_refuses() {
    assert_parse_errors(&[
        "CREATE TABLE t (,)",
        "CREATE TABLE t (a INT64 zzz)",
        "CREATE TABLE t (a FUNCTION<INT64->INT64>)",
        "CREATE TABLE t (a INT64 CONSTRAINT c)",
        "CREATE TABLE t (a INT64, PRIMARY KEY a)",
        "CREATE TABLE t (a STRUCT<INT64 OPTIONS(x=1)>)",
    ]);
}
