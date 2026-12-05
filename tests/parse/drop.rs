use crate::support::{assert_parse_error_messages, assert_parse_errors, assert_parses, dump};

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
fn drop_aggregate_function_is_answered_at_the_reduce_and_beats_the_three_below_it() {
    for sql in [
        "drop aggregate function f",
        "drop aggregate function ds.f",
        "drop aggregate function if exists f",
        "drop aggregate function f(int64)",
        "drop aggregate function f ON t",
        "drop aggregate function f RESTRICT",
        "drop aggregate function f(int64) ON t RESTRICT",
        "drop aggregate function f RESTRICT extra",
    ] {
        assert_parse_error_messages(&[(
            sql,
            "ERROR: DROP AGGREGATE FUNCTION is not supported, use DROP FUNCTION [at 1:6]",
        )]);
    }
}

#[test]
fn drop_forms_real_googlesql_also_rejects() {
    assert_parse_errors(&[
        "drop",
        "drop ;",
        "drop table",
        "drop table bar baz",
        "drop table if",
        "drop table if exists",
        "drop table bar RESTRICT",
        "drop schema foo INVALID",
        "drop aggregate function foo",
        "drop external table function foo",
    ]);
}

#[test]
fn every_undrop_object_kind_but_schema_raises_the_gate_upstream_ships() {
    for (sql, kind) in [
        ("UNDROP VIEW v", "VIEW"),
        ("UNDROP MATERIALIZED VIEW v", "MATERIALIZED VIEW"),
        ("UNDROP APPROX VIEW v", "APPROX VIEW"),
        ("UNDROP FUNCTION f", "FUNCTION"),
        ("UNDROP AGGREGATE FUNCTION f", "AGGREGATE FUNCTION"),
        ("UNDROP PROCEDURE p", "PROCEDURE"),
        ("UNDROP INDEX i", "INDEX"),
        ("UNDROP SEARCH INDEX i", "SEARCH INDEX"),
        ("UNDROP VECTOR INDEX i", "VECTOR INDEX"),
        ("UNDROP AI INDEX i", "AI INDEX"),
        ("UNDROP MODEL m", "MODEL"),
        ("UNDROP DATABASE d", "DATABASE"),
        ("UNDROP CONNECTION c", "CONNECTION"),
        ("UNDROP CONSTANT c", "CONSTANT"),
        ("UNDROP SEQUENCE s", "SEQUENCE"),
        ("UNDROP EXTERNAL TABLE t", "EXTERNAL TABLE"),
        ("UNDROP EXTERNAL SCHEMA s", "EXTERNAL SCHEMA"),
        ("UNDROP PROPERTY GRAPH g", "PROPERTY GRAPH"),
        ("UNDROP PROPERTY GRAPH TYPE g", "PROPERTY GRAPH TYPE"),
        ("UNDROP LIVE TABLE t", "LIVE TABLE"),
        ("UNDROP VIEW IF NOT EXISTS v", "VIEW"),
        ("UNDROP VIEW v OPTIONS(a=1)", "VIEW"),
        ("UNDROP VIEW v EXTRA", "VIEW"),
        ("UNDROP VIEW v;", "VIEW"),
    ] {
        assert_parse_error_messages(&[(
            sql,
            &format!("ERROR: UNDROP {kind} is not supported [at 1:8]"),
        )]);
    }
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
