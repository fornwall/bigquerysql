use crate::nestings::ParseRoot;
use crate::support::{assert_accepts, assert_parse_errors, assert_parses};

#[test]
fn every_function_statement_the_parser_accepts() {
    assert_parses(&[
        "create function my_func (x FUNCTION<()->INT64>) as (1)",
        "create function my_func (x ARRAY<INT64>) as (1)",
        "CREATE FUNCTION f(x INT64 DEFAULT 1) AS (x)",
        "CREATE AGGREGATE FUNCTION f(x INT64 DEFAULT 1 NOT AGGREGATE) AS (x)",
        "CREATE TABLE FUNCTION f(x INT64 DEFAULT 1) AS SELECT 1",
        "DROP FUNCTION f(x INT64 DEFAULT 1)",
        "CREATE FUNCTION f(x INT64 AS a DEFAULT 1 + 2 * 3) AS (1)",
        "CREATE FUNCTION f(x INT64 DEFAULT (SELECT 1)) AS (x)",
        "CREATE FUNCTION f(x INT64 DEFAULT CASE WHEN true THEN 1 END) AS (1)",
        "CREATE FUNCTION f(x ARRAY<INT64> DEFAULT [1,2]) AS (1)",
        "CREATE FUNCTION f(x INT64 DEFAULT NOT true) AS (1)",
        "CREATE FUNCTION f(cols COLUMN_LIST_SPEC DEFAULT COLUMNS([])) AS (1)",
        "CREATE FUNCTION f(x INT64 DEFAULT COLUMNS) AS (1)",
        "create function fn(x ANY PROTO) as (1)",
        "create function fn(x ANY ENUM) as (1)",
        "create function fn(x ANY STRUCT) as (1)",
        "create function fn(x ANY ARRAY) as (1)",
        "create function fn(x ANY TABLE) as (1)",
        "create function fn(x ANY STRING) as (1)",
        "create external table t options()",
        "create table function f() returns table<x array<int64>>",
        "CREATE OR REPLACE TEMP PROCEDURE IF NOT EXISTS p() OPTIONS() BEGIN END",
        "CREATE PUBLIC PROCEDURE p() BEGIN END",
        "CREATE PRIVATE PROCEDURE p.q.r() BEGIN END",
        "CREATE PROCEDURE p(`OUT` int32) BEGIN END",
        "CREATE PROCEDURE p(OUT OUT int32) BEGIN END",
        "CREATE PROCEDURE p(OUT a string) BEGIN DECLARE x int32; SET a = \"t\"; END",
        "CREATE PROCEDURE p() BEGIN EXCEPTION WHEN ERROR THEN SELECT 1; END",
        "CREATE PROCEDURE p() LANGUAGE PYTHON",
        "CREATE PROCEDURE p() EXTERNAL SECURITY DEFINER LANGUAGE js AS \"x\"",
        "CREATE PROCEDURE p() WITH CONNECTION DEFAULT LANGUAGE js",
        "CREATE PROCEDURE p() BEGIN SELECT 1; lbl: LOOP BREAK; END LOOP; END",
        "CREATE PROCEDURE p() BEGIN BEGIN lbl: BEGIN END; END; END",
        "CREATE PROCEDURE p() BEGIN WHILE true DO lbl: LOOP BREAK; END LOOP; END WHILE; END",
        "CREATE PROCEDURE p() BEGIN IF true THEN lbl: LOOP BREAK; END LOOP; END IF; END",
        "CREATE PROCEDURE p() BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN lbl: BEGIN END; END",
        "CREATE PROCEDURE p() BEGIN ((TABLE t)); END",
        "CREATE PROCEDURE p() BEGIN (((TABLE t))); END",
        "CREATE PROCEDURE p() BEGIN @{a=1} TABLE t; END",
        "CREATE PROCEDURE p() BEGIN SELECT 1; TABLE t; END",
        "CREATE PROCEDURE p() BEGIN BEGIN TABLE t; END; END",
        "CREATE PROCEDURE p() BEGIN IF true THEN TABLE t; END IF; END",
        "CREATE PROCEDURE p() BEGIN SELECT 1; EXCEPTION WHEN ERROR THEN TABLE t; END",
    ]);
    assert_accepts(
        ParseRoot::Script,
        &[
            "BEGIN lbl: LOOP BREAK; END LOOP; END;",
            "BEGIN TABLE t; END;",
            "BEGIN (TABLE t); END;",
        ],
    );
}

#[test]
fn every_function_statement_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "create function ;",
            "Syntax error: Unexpected \";\" at [1:17]",
        ),
        (
            "create function fn(my.path.s string) as (1)",
            "Syntax error: Expected \")\" but got identifier \"string\" at [1:30]",
        ),
        (
            "create table function f as select 1",
            "Syntax error: Expected \"(\" but got keyword AS at [1:25]",
        ),
        (
            "create table function f() language js sql security invoker",
            "Syntax error: Expected end of input but got keyword SQL at [1:39]",
        ),
        (
            "create table function f() options(a=b) language js options(c=d)",
            "Syntax error: Duplicate OPTIONS clause at [1:59]",
        ),
        (
            "create table function f() as select 1 options(a=b)",
            "Syntax error: Expected end of input but got \"(\" at [1:46]",
        ),
    ]);
}

#[test]
fn every_function_statement_the_script_root_accepts() {
    assert_accepts(
        ParseRoot::Script,
        &[
            "CREATE PROCEDURE p() BEGIN SELECT 1; END;",
            "CREATE PROCEDURE p(OUT a int64) LANGUAGE js AS \"x\";\nSELECT 1;",
        ],
    );
}
