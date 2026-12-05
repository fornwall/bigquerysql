use crate::support::{
    assert_parse_error_messages_and_bigquery, assert_parse_errors, assert_parses,
};

#[test]
fn bracket_identifier_hints_follow_the_service_position_only() {
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "UPDATE [foo] SET x=1 WHERE true",
                "ERROR: Syntax error: Unexpected \"[\" [at 1:8]",
                "Syntax error: Unexpected \"[\" at [1:8]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
            ),
            (
                "DELETE FROM foo.[x] WHERE true",
                "ERROR: Syntax error: Unexpected \"[\" [at 1:17]",
                "Syntax error: Unexpected \"[\" at [1:17]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
            ),
            (
                "SELECT 1 AS [foo]",
                "ERROR: Syntax error: Unexpected \"[\" [at 1:13]",
                "Syntax error: Unexpected \"[\" at [1:13]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
            ),
            (
                "SELECT CAST(1 AS [x])",
                "ERROR: Syntax error: Unexpected \"[\" [at 1:18]",
                "Syntax error: Unexpected \"[\" at [1:18]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
            ),
            (
                "SELECT .[x]",
                "ERROR: Syntax error: Unexpected \".\" [at 1:8]",
                "Syntax error: Unexpected \".\" at [1:8]",
            ),
        ],
        "smallquery-billing dry runs, 2026-09-15; table, alias, and type contexts share the hint",
    );
}

#[test]
fn every_token_the_parser_accepts() {
    assert_parses(&[
        "SELECT @a.b FROM t",
        "select @@ a.b.c",
        "select @@a.b.c",
        "select @@ aId AS t",
        "select * from T where @ aId = @ bId",
        "select @`ValidIds` from T",
        "select 1, @ x from t",
        "select 1, @@ x from t",
        "select 1 from t tablesample bernoulli (@ x percent)",
        "select 1 from t tablesample bernoulli (@@ x percent)",
        "create table t (a string collate @ c)",
        "create row access policy p1 on t1 grant to (@ u) filter using(true)",
        "select 1 /* a /* b */ + 2",
        "select 1 /**/ + 2",
        "select 1 /***/ + 2",
        "select 1 /* # -- */ + 2",
        "select 1 -- /* c\n + 2",
        "SELECT CAST(1 AS ARRAY<ARRAY<INT64>>)",
        "SELECT CAST(1 AS ARRAY<STRUCT<a ARRAY<INT64>>>)",
        "SELECT 1 >> 2",
        "SELECT 1 <> 2",
        "SELECT @@ struct <> 1",
        "SELECT @ struct <> 1",
        "SELECT @@ STRUCT<>1",
        "SELECT @ STRUCT<>1",
        "SELECT @@/*c*/struct <> 1",
        "SELECT 1 WHERE @ struct <> 1",
        "SELECT @ struct <> 1 FROM t",
        "SELECT @@struct <> 1",
        "SELECT @struct <> 1",
        "SELECT @@ struct . from",
        "SELECT `struct` <> 1",
        "SELECT a.struct <> 1",
        "SELECT **a",
        "SELECT COUNT(**COLUMNS(['a']))",
    ]);
}

#[test]
fn every_token_the_parser_refuses() {
    assert_parse_errors(&[
        "SELECT 1 ?",
        "SELECT * `replace` (1 AS a) FROM t",
        "`drop` TABLE x",
        "SELECT * FROM Users TABLESAMPLE SYSTEM (1 PERCENT) WITH `weight`",
        "SELECT * FROM Users TABLESAMPLE SYSTEM (1 PERCENT) `repeatable` (2)",
        r#"SELECT CAST(1 AS STRING `format` "x")"#,
        "SELECT * FROM Users TABLESAMPLE SYSTEM (1 `percent`)",
        "select f1 from T group by f1 having f1 < 5 `qualify` x",
    ]);
    assert_parses(&[
        "SELECT * replace (1 AS a) FROM t",
        "CREATE table x (a INT64)",
        "drop TABLE x",
    ]);
}

const MEASURED_BY_DRY_RUN: &str = "Re-asked with --refresh against bigquerytest-503519 on \
     2026-09-27: TYPES, CONDITION and DATA_POLICY, which an earlier sweep of `DROP PROPERTY GRAPH g \
     <W>` found described as `identifier \"W\"`, are now described as `keyword W` like every other \
     word of the keyword table, and none of them heads a generic-entity statement any more";

#[test]
fn every_nonreserved_keyword_is_described_as_a_keyword() {
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "UNDROP TYPES p",
                "ERROR: Syntax error: Unexpected keyword TYPES [at 1:8]",
                "Syntax error: Unexpected keyword TYPES at [1:8]",
            ),
            (
                "UNDROP CONDITION p",
                "ERROR: Syntax error: Unexpected keyword CONDITION [at 1:8]",
                "Syntax error: Unexpected keyword CONDITION at [1:8]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE types (t)",
                "ERROR: Syntax error: Expected keyword TABLES but got keyword TYPES [at 1:30]",
                "Syntax error: Expected keyword TABLES but got keyword TYPES at [1:30]",
            ),
            (
                "DROP PROPERTY GRAPH g Condition",
                "ERROR: Syntax error: Expected end of input but got keyword CONDITION [at 1:23]",
                "Syntax error: Expected end of input but got keyword CONDITION at [1:23]",
            ),
            (
                "DROP PROPERTY GRAPH g data_policy",
                "ERROR: Syntax error: Expected end of input but got keyword DATA_POLICY \
                 [at 1:23]",
                "Syntax error: Expected end of input but got keyword DATA_POLICY at [1:23]",
            ),
            (
                "UNDROP TABLES p",
                "ERROR: Syntax error: Unexpected keyword TABLES [at 1:8]",
                "Syntax error: Unexpected keyword TABLES at [1:8]",
            ),
        ],
        MEASURED_BY_DRY_RUN,
    );
}

#[test]
fn a_keyword_heads_no_generic_entity_statement_but_its_own() {
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "DROP TYPES x",
                "ERROR: Syntax error: Unexpected keyword TYPES [at 1:6]",
                "Syntax error: Unexpected keyword TYPES at [1:6]",
            ),
            (
                "CREATE CONDITION a.b",
                "ERROR: Syntax error: Unexpected keyword CONDITION [at 1:8]",
                "Syntax error: Unexpected keyword CONDITION at [1:8]",
            ),
            (
                "ALTER CONDITION a SET OPTIONS(x=1)",
                "ERROR: Syntax error: Unexpected keyword CONDITION [at 1:7]",
                "Syntax error: Unexpected keyword CONDITION at [1:7]",
            ),
            (
                "ALTER SCHEMA s ADD CONDITION r OPTIONS(a=b)",
                "ERROR: Syntax error: Unexpected keyword CONDITION [at 1:20]",
                "Syntax error: Unexpected keyword CONDITION at [1:20]",
            ),
            (
                "ALTER SCHEMA s DROP TYPES r",
                "ERROR: Syntax error: Unexpected keyword TYPES [at 1:21]",
                "Syntax error: Unexpected keyword TYPES at [1:21]",
            ),
            (
                "ALTER SCHEMA s ADD DATA_POLICY r OPTIONS(a=b)",
                "ERROR: Syntax error: Unexpected keyword DATA_POLICY [at 1:20]",
                "Syntax error: Unexpected keyword DATA_POLICY at [1:20]",
            ),
            (
                "CREATE TEMP DATA_POLICY x",
                "ERROR: Syntax error: Unexpected keyword DATA_POLICY [at 1:13]",
                "Syntax error: Unexpected keyword DATA_POLICY at [1:13]",
            ),
        ],
        &format!(
            "DATA_POLICY still heads CREATE, ALTER and DROP DATA_POLICY, the statements \
             BigQuery's grammar gives it, but no nested object type.\n{MEASURED_BY_DRY_RUN}",
        ),
    );
}
