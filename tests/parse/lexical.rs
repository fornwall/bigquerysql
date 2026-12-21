use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn bracket_identifier_hints_follow_the_bigquery_position_only() {
    // Measured by dry runs on smallquery-billing on 2026-09-15; table, alias and type contexts
    // share the hint.
    assert_parse_errors(&[
        (
            "UPDATE [foo] SET x=1 WHERE true",
            "Syntax error: Unexpected \"[\" at [1:8]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
        ),
        (
            "DELETE FROM foo.[x] WHERE true",
            "Syntax error: Unexpected \"[\" at [1:17]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
        ),
        (
            "SELECT 1 AS [foo]",
            "Syntax error: Unexpected \"[\" at [1:13]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
        ),
        (
            "SELECT CAST(1 AS [x])",
            "Syntax error: Unexpected \"[\" at [1:18]. If this is a table identifier, escape the name with `, e.g. `table.name` rather than [table.name].",
        ),
        ("SELECT .[x]", "Syntax error: Unexpected \".\" at [1:8]"),
    ]);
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
        "SELECT * replace (1 AS a) FROM t",
        "CREATE table x (a INT64)",
        "drop TABLE x",
    ]);
}

/// BigQuery dry runs of 2026-12-21.
#[test]
fn except_after_an_at_sign_is_a_name() {
    assert_parses(&[
        "SELECT @ EXCEPT",
        "SELECT @ except AS x",
        "SELECT @@ except",
    ]);
    assert_parse_errors(&[
        (
            "SELECT @ except (1)",
            "Syntax error: Function call cannot be applied to this expression. Function calls \
             require a path, e.g. a.b.c() at [1:17]",
        ),
        (
            "SELECT @ EXCEPT ALL SELECT 1",
            "Syntax error: Expected end of input but got keyword ALL at [1:17]",
        ),
        (
            "SELECT @ EXCEPT DISTINCT SELECT 1",
            "Syntax error: Expected end of input but got keyword DISTINCT at [1:17]",
        ),
    ]);
}

#[test]
fn every_token_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "SELECT 1 ?",
            "Syntax error: Expected end of input but got \"?\" at [1:10]",
        ),
        (
            "SELECT * `replace` (1 AS a) FROM t",
            "Syntax error: Expected end of input but got identifier `replace` at [1:10]",
        ),
        (
            "`drop` TABLE x",
            "Syntax error: Unexpected identifier `drop` at [1:1]",
        ),
        (
            "SELECT * FROM Users TABLESAMPLE SYSTEM (1 PERCENT) WITH `weight`",
            "Syntax error: Expected keyword WEIGHT but got identifier `weight` at [1:57]",
        ),
        (
            "SELECT * FROM Users TABLESAMPLE SYSTEM (1 PERCENT) `repeatable` (2)",
            "Syntax error: Expected end of input but got identifier `repeatable` at [1:52]",
        ),
        (
            r#"SELECT CAST(1 AS STRING `format` "x")"#,
            "Syntax error: Expected \")\" or keyword FORMAT but got identifier `format` at [1:25]",
        ),
        (
            "SELECT * FROM Users TABLESAMPLE SYSTEM (1 `percent`)",
            "Syntax error: Expected keyword PERCENT or keyword ROWS but got identifier `percent` \
             at [1:43]",
        ),
        (
            "select f1 from T group by f1 having f1 < 5 `qualify` x",
            "Syntax error: Expected end of input but got identifier `qualify` at [1:44]",
        ),
    ]);
}

// The replies in the next two tests were measured again on bigquerytest-503519 on 2026-09-27:
// TYPES, CONDITION and DATA_POLICY, which an earlier sweep of `DROP PROPERTY GRAPH g <W>` found
// described as `identifier "W"`, are now described as `keyword W` like every other keyword, and
// none of them heads a generic-entity statement any more.

#[test]
fn every_nonreserved_keyword_is_described_as_a_keyword() {
    assert_parse_errors(&[
        (
            "UNDROP TYPES p",
            "Syntax error: Unexpected keyword TYPES at [1:8]",
        ),
        (
            "UNDROP CONDITION p",
            "Syntax error: Unexpected keyword CONDITION at [1:8]",
        ),
        (
            "CREATE PROPERTY GRAPH g NODE types (t)",
            "Syntax error: Expected keyword TABLES but got keyword TYPES at [1:30]",
        ),
        (
            "DROP PROPERTY GRAPH g Condition",
            "Syntax error: Expected end of input but got keyword CONDITION at [1:23]",
        ),
        (
            "DROP PROPERTY GRAPH g data_policy",
            "Syntax error: Expected end of input but got keyword DATA_POLICY at [1:23]",
        ),
        (
            "UNDROP TABLES p",
            "Syntax error: Unexpected keyword TABLES at [1:8]",
        ),
    ]);
}

#[test]
fn a_keyword_heads_no_generic_entity_statement_but_its_own() {
    // DATA_POLICY still heads CREATE, ALTER and DROP DATA_POLICY, the statements BigQuery's grammar
    // gives it, but no nested object type.
    assert_parse_errors(&[
        (
            "DROP TYPES x",
            "Syntax error: Unexpected keyword TYPES at [1:6]",
        ),
        (
            "CREATE CONDITION a.b",
            "Syntax error: Unexpected keyword CONDITION at [1:8]",
        ),
        (
            "ALTER CONDITION a SET OPTIONS(x=1)",
            "Syntax error: Unexpected keyword CONDITION at [1:7]",
        ),
        (
            "ALTER SCHEMA s ADD CONDITION r OPTIONS(a=b)",
            "Syntax error: Unexpected keyword CONDITION at [1:20]",
        ),
        (
            "ALTER SCHEMA s DROP TYPES r",
            "Syntax error: Unexpected keyword TYPES at [1:21]",
        ),
        (
            "ALTER SCHEMA s ADD DATA_POLICY r OPTIONS(a=b)",
            "Syntax error: Unexpected keyword DATA_POLICY at [1:20]",
        ),
        (
            "CREATE TEMP DATA_POLICY x",
            "Syntax error: Unexpected keyword DATA_POLICY at [1:13]",
        ),
    ]);
}
