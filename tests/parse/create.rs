use crate::support::{assert_parse_error_messages_and_bigquery, assert_parses};
use bigquerysql::ast::StatementKind;
use bigquerysql::parse;

#[test]
fn every_create_head_the_parser_accepts() {
    assert_parses(&[
        "CREATE AGGREGATE FUNCTION f() AS (1)",
        "CREATE TEMP AGGREGATE FUNCTION f() AS (1)",
        "CREATE OR REPLACE AGGREGATE FUNCTION f() AS (1)",
        "CREATE AGGREGATE FUNCTION IF NOT EXISTS f() AS (1)",
        "CREATE TABLE aggregate (a INT64)",
        "CREATE SNAPSHOT TABLE t CLONE u",
        "CREATE TEMP PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE PUBLIC PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE SNAPSHOT SCHEMA s CLONE u",
        "CREATE CONNECTION c OPTIONS()",
        "CREATE DATA_POLICY dp OPTIONS(x=1)",
        "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t",
        "CREATE TEMP EXTERNAL SCHEMA s WITH CONNECTION c OPTIONS(x=1)",
        "CREATE EXTERNAL SCHEMA s WITH CONNECTION c OPTIONS(x=1)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE PROPERTY GRAPH g.h NODE TABLES (t)",
        "CREATE PROPERTY GRAPH `g` NODE TABLES (t)",
        "CREATE PROPERTY GRAPH IF NOT EXISTS g NODE TABLES (t)",
        "CREATE OR REPLACE PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t) OPTIONS(a=1)",
    ]);
}

#[test]
fn type_after_property_graph_names_the_graph_only_where_no_graph_type_can_follow() {
    const MEASURED_BY_DRY_RUN: &str = "Dry runs against bigquerytest-503519 on 2026-09-27: the \
         service parses CREATE PROPERTY GRAPH TYPE and refuses it afterwards with `Statement not \
         supported: CreatePropertyGraphTypeStatement`, except where the word after TYPE can only \
         continue a graph name";

    for (sql, name_path, reply) in [
        (
            "CREATE PROPERTY GRAPH TYPE NODE TABLES (t)",
            &["TYPE"][..],
            "PropertyGraph \"TYPE\" must be qualified with a dataset \
             (e.g. dataset.property_graph).",
        ),
        (
            "CREATE PROPERTY GRAPH TYPE.a NODE TABLES (t)",
            &["TYPE", "a"][..],
            "Table \"t\" must be qualified with a dataset (e.g. dataset.table).",
        ),
        (
            "CREATE PROPERTY GRAPH IF NOT EXISTS TYPE NODE TABLES (t)",
            &["TYPE"][..],
            "PropertyGraph \"TYPE\" must be qualified with a dataset \
             (e.g. dataset.property_graph).",
        ),
    ] {
        let stmt = parse(sql).unwrap_or_else(|e| {
            panic!("`{sql}` must parse as a graph named TYPE: {e}\n{MEASURED_BY_DRY_RUN}")
        });
        let StatementKind::CreatePropertyGraph(create) = &stmt.kind else {
            panic!("`{sql}` parsed as something other than CREATE PROPERTY GRAPH");
        };
        let parsed_name: Vec<&str> = create.name.names.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            parsed_name, name_path,
            "the service takes `{sql}` past its parser to the resolver, whose reply is \
             `{reply}` — a complaint about the graph named TYPE.\n{MEASURED_BY_DRY_RUN}",
        );
    }

    for sql in [
        "CREATE PROPERTY GRAPH TYPE g NODE TYPES (t)",
        "CREATE PROPERTY GRAPH TYPE IF NOT EXISTS g NODE TYPES (t)",
        "CREATE OR REPLACE PROPERTY GRAPH TYPE g NODE TYPES (t)",
        "CREATE TEMP PROPERTY GRAPH TYPE g NODE TYPES (t)",
        "CREATE PROPERTY GRAPH TYPE TYPE NODE TYPES (t)",
    ] {
        let stmt = parse(sql).unwrap_or_else(|e| panic!("`{sql}`: {e}\n{MEASURED_BY_DRY_RUN}"));
        assert!(
            matches!(stmt.kind, StatementKind::CreatePropertyGraphType(_)),
            "`{sql}` is a CREATE PROPERTY GRAPH TYPE statement\n{MEASURED_BY_DRY_RUN}",
        );
    }

    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE PROPERTY GRAPH TYPE g NODE TABLES (t)",
                "ERROR: Syntax error: Expected keyword TYPES but got keyword TABLES [at 1:35]",
                "Syntax error: Expected keyword TYPES but got keyword TABLES at [1:35]",
            ),
            (
                "CREATE PROPERTY GRAPH TYPE NODE TYPES ()",
                "ERROR: Syntax error: Expected \".\" or keyword NODE but got keyword TYPES \
                 [at 1:33]",
                "Syntax error: Expected \".\" or keyword NODE but got keyword TYPES at [1:33]",
            ),
        ],
        MEASURED_BY_DRY_RUN,
    );
}
