use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_table_statement_the_parser_accepts() {
    assert_parses(&[
        "CREATE TABLE t",
        "CREATE TABLE t AS SELECT 1",
        "CREATE TABLE t AS (SELECT 1)",
        "CREATE TABLE t AS WITH q AS (SELECT 1) SELECT * FROM q",
        "CREATE TABLE t OPTIONS(x=y) AS SELECT 1",
        "CREATE TABLE t CLONE t2",
        "CREATE TABLE t COPY t2",
        "CREATE TABLE t CLONE a.b WHERE x = 1",
        "CREATE TABLE t COPY `a-b`.c WHERE x = 1",
        "CREATE TABLE t CLONE t2 FOR SYSTEM_TIME AS OF ts",
        "CREATE TABLE t COPY t2 FOR SYSTEM TIME AS OF ts WHERE a = 1",
        "CREATE TABLE t CLONE c COPY p",
        "CREATE OR REPLACE TEMP TABLE IF NOT EXISTS t (a int64) CLONE ds.src \
         WHERE a > 1 PARTITION BY a CLUSTER BY a OPTIONS(x=1)",
        "CREATE TABLE t clone t2 where x = 1 as select 1",
        "create live table t as select 1",
        "CREATE LIVE TABLE my_path.utmtable.Sink AS SELECT 1",
        "CREATE LIVE TABLE my-project.d.t AS SELECT 1",
        "CREATE LIVE TABLE t DEFAULT COLLATE 'und:ci' AS SELECT 1",
        "CREATE LIVE TABLE t PARTITION BY x AS SELECT 1, 2 as x",
        "CREATE LIVE TABLE t WITH CONNECTION c AS SELECT 1",
        "CREATE SNAPSHOT TABLE t CLONE u",
        "create snapshot table t clone u",
        "CREATE OR REPLACE SNAPSHOT TABLE t CLONE u",
        "CREATE SNAPSHOT TABLE IF NOT EXISTS t CLONE u",
        "CREATE SNAPSHOT TABLE `p-q`.r CLONE `s-t`.u",
        "CREATE SNAPSHOT TABLE p-q.r CLONE s-t.u",
        "CREATE SNAPSHOT TABLE t CLONE u FOR SYSTEM_TIME AS OF ts",
        "CREATE SNAPSHOT TABLE t CLONE u FOR SYSTEM TIME AS OF ts WHERE a = 1",
        "CREATE SNAPSHOT TABLE t CLONE u WHERE a = 1",
        "CREATE SNAPSHOT TABLE t CLONE u OPTIONS()",
        "CREATE SNAPSHOT TABLE t CLONE u OPTIONS(x=1, y='z')",
        "CREATE SNAPSHOT SCHEMA s CLONE u",
        "create snapshot schema s clone u",
        "CREATE SNAPSHOT SCHEMA s CLONE u;",
        "CREATE OR REPLACE SNAPSHOT SCHEMA s CLONE u",
        "CREATE SNAPSHOT SCHEMA IF NOT EXISTS s CLONE u",
        "CREATE SNAPSHOT SCHEMA IF NOT EXISTS s CLONE u OPTIONS(x=1)",
        "CREATE SNAPSHOT SCHEMA s CLONE u FOR SYSTEM TIME AS OF ts",
        "CREATE SNAPSHOT SCHEMA s CLONE u OPTIONS()",
        "CREATE SNAPSHOT SCHEMA s CLONE u WHERE a = 1",
        "CREATE SNAPSHOT SCHEMA s-1.s2 CLONE u-1.u2",
        "CREATE TABLE t AS GRAPH aml INSERT (a)",
        "CLONE DATA INTO ds.t FROM ds.s WHERE timestamp = NOW()",
        "CLONE DATA INTO my-p.ds.t FROM my-p.ds.s",
        "CLONE DATA INTO t FROM a where x = 1 UNION ALL b where y = 2",
    ]);
}

#[test]
fn every_table_statement_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "CREATE TABLE t CLONE",
            "Syntax error: Unexpected end of statement at [1:21]",
        ),
        (
            "CREATE TABLE t COPY",
            "Syntax error: Unexpected end of statement at [1:20]",
        ),
        (
            "CREATE TABLE t CLONE t2 WHERE",
            "Syntax error: Unexpected end of statement at [1:30]",
        ),
        (
            "CREATE TABLE t CLONE t2 COPY",
            "Syntax error: Unexpected end of statement at [1:29]",
        ),
        (
            "CREATE TABLE t COPY t2 LIKE s",
            "Syntax error: Expected end of input but got keyword LIKE at [1:24]",
        ),
        (
            "CREATE EXTERNAL TABLE t CLONE t2 OPTIONS(x=1)",
            "Syntax error: Unexpected keyword CLONE at [1:25]",
        ),
        (
            "CREATE TABLE (a INT64)",
            "Syntax error: Unexpected \"(\" at [1:14]",
        ),
        (
            "CREATE TABLE AS SELECT 1",
            "Syntax error: Unexpected keyword AS at [1:14]",
        ),
        (
            "CREATE TABLE t (a INT64",
            "Syntax error: Expected \")\" or \",\" but got end of statement at [1:24]",
        ),
        (
            "CREATE OR foo TABLE t (a INT64)",
            "Syntax error: Expected keyword REPLACE but got identifier \"foo\" at [1:11]",
        ),
    ]);
}
