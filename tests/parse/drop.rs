use crate::support::{assert_parse_errors, assert_parses, dump};

#[test]
fn every_ported_drop_object_kind_dumps_its_own_name() {
    for (sql, label) in [
        ("drop view v", "VIEW"),
        ("drop index i", "INDEX"),
        ("drop constant c", "CONSTANT"),
        ("drop database d", "DATABASE"),
        ("drop model m", "MODEL"),
        ("drop connection cn", "CONNECTION"),
        ("drop sequence s", "SEQUENCE"),
        ("drop procedure p", "PROCEDURE"),
        ("drop external schema es", "EXTERNAL SCHEMA"),
        ("drop approx view av", "APPROX VIEW"),
        ("drop live table lt", "LIVE TABLE"),
        ("drop property graph g", "PROPERTY GRAPH"),
        ("drop property graph type", "PROPERTY GRAPH"),
    ] {
        let tree = dump(sql);
        assert!(
            tree.starts_with(&format!("DropStatement {label} ")),
            "{sql} -> {tree}"
        );
    }
}

#[test]
fn every_drop_form_with_a_dedicated_upstream_node_dumps_that_node() {
    for (kind, tail, label) in [
        ("function", "foo", "DropFunctionStatement"),
        ("table function", "foo", "DropTableFunctionStatement"),
        ("snapshot table", "a", "DropSnapshotTableStatement"),
        ("materialized view", "a", "DropMaterializedViewStatement"),
        ("search index", "i", "DropSearchIndexStatement"),
        ("vector index", "i on t", "DropVectorIndexStatement"),
        ("ai index", "i on t", "DropAiIndexStatement"),
    ] {
        let sql = format!("drop {kind} {tail}");
        let tree = dump(&sql);
        assert!(tree.starts_with(&format!("{label} [")), "{sql} -> {tree}");
        let sql = format!("drop {kind} if exists {tail}");
        let tree = dump(&sql);
        assert!(
            tree.starts_with(&format!("{label}(is_if_exists) [")),
            "{sql} -> {tree}"
        );
    }
}

#[test]
fn drop_forms_real_googlesql_also_rejects() {
    assert_parse_errors(&[
        ("drop", "Syntax error: Unexpected end of statement at [1:5]"),
        ("drop ;", "Syntax error: Unexpected \";\" at [1:6]"),
        (
            "drop table",
            "Syntax error: Unexpected end of statement at [1:11]",
        ),
        (
            "drop table bar baz",
            "Syntax error: Expected end of input but got identifier \"baz\" at [1:16]",
        ),
        (
            "drop table if",
            "Syntax error: Expected keyword EXISTS but got end of statement at [1:14]",
        ),
        (
            "drop table if exists",
            "Syntax error: Unexpected end of statement at [1:21]",
        ),
        (
            "drop table bar RESTRICT",
            "Syntax error: Expected end of input but got keyword RESTRICT at [1:16]",
        ),
        (
            "drop schema foo INVALID",
            "Syntax error: Expected end of input but got identifier \"INVALID\" at [1:17]",
        ),
        (
            "drop aggregate function foo",
            "DROP AGGREGATE FUNCTION is not supported, use DROP FUNCTION at [1:6]",
        ),
        (
            "drop external table function foo",
            "EXTERNAL TABLE FUNCTION is not supported at [1:6]",
        ),
    ]);
}

#[test]
fn every_shape_undrop_schema_admits_parses() {
    assert_parses(&[
        "UNDROP SCHEMA s.t",
        "UNDROP SCHEMA `p`.s",
        "UNDROP SCHEMA IF NOT EXISTS s",
        "UNDROP SCHEMA s OPTIONS(a=1)",
        "UNDROP SCHEMA s OPTIONS()",
        "UNDROP SCHEMA s FOR SYSTEM_TIME AS OF x",
        "UNDROP SCHEMA s FOR SYSTEM TIME AS OF x",
        "UNDROP SCHEMA s FOR SYSTEM_TIME AS OF TIMESTAMP '2026-01-01'",
        "UNDROP SCHEMA IF NOT EXISTS s FOR SYSTEM_TIME AS OF x OPTIONS(a=1)",
        "UNDROP SCHEMA s;",
        "undrop schema s",
    ]);
}
