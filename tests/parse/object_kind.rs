use crate::support::assert_parse_error_messages_and_bigquery;
use bigquerysql::ast::{SchemaObjectKind, StatementKind};
use bigquerysql::parse;

const MEASURED_BY_DRY_RUN: &str = "Re-asked with --refresh against bigquerytest-503519 on \
     2026-09-27: TYPE after PROPERTY GRAPH is the PROPERTY GRAPH TYPE object kind unless what \
     follows it can only continue or end a graph name, as googlesql_frontend's lookahead decides";

#[test]
fn type_after_property_graph_is_an_object_kind_unless_only_a_name_can_follow() {
    for sql in [
        "DROP PROPERTY GRAPH TYPE g",
        "DROP PROPERTY GRAPH TYPE g.h",
        "DROP PROPERTY GRAPH TYPE IF EXISTS g",
        "DROP PROPERTY GRAPH TYPE type",
        "DROP PROPERTY GRAPH TYPE type.foo",
        "DROP PROPERTY GRAPH TYPE node",
        "DROP PROPERTY GRAPH type NODE",
    ] {
        let stmt = parse(sql).unwrap_or_else(|e| panic!("`{sql}`: {e}\n{MEASURED_BY_DRY_RUN}"));
        let StatementKind::Drop(drop) = &stmt.kind else {
            panic!("`{sql}` parsed as something other than DROP");
        };
        assert_eq!(
            drop.object_kind,
            SchemaObjectKind::PropertyGraphType,
            "the service answers `{sql}` with `Unsupported target type PROPERTY GRAPH TYPE in \
             DROP statement` at its first character\n{MEASURED_BY_DRY_RUN}",
        );
    }
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "DROP PROPERTY GRAPH TYPE g CASCADE",
                "ERROR: Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH TYPE [at 1:28]",
                "Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH TYPE at [1:28]",
            ),
            (
                "DROP PROPERTY GRAPH TYPE cascade",
                "ERROR: Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH [at 1:26]",
                "Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH at [1:26]",
            ),
            (
                "DROP PROPERTY GRAPH type CASCADE",
                "ERROR: Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH [at 1:26]",
                "Syntax error: 'CASCADE' is not supported for DROP PROPERTY GRAPH at [1:26]",
            ),
            (
                "DROP PROPERTY GRAPH type RESTRICT",
                "ERROR: Syntax error: 'RESTRICT' is not supported for DROP PROPERTY GRAPH [at 1:26]",
                "Syntax error: 'RESTRICT' is not supported for DROP PROPERTY GRAPH at [1:26]",
            ),
            (
                "DROP PROPERTY GRAPH type ON x",
                "ERROR: DROP PROPERTY GRAPH does not support the ON clause [at 1:26]",
                "DROP PROPERTY GRAPH does not support the ON clause at [1:26]",
            ),
            (
                "DROP PROPERTY GRAPH type (a)",
                "ERROR: Syntax error: Parameters are only supported for DROP FUNCTION [at 1:26]",
                "Syntax error: Parameters are only supported for DROP FUNCTION at [1:26]",
            ),
            (
                "ALTER PROPERTY GRAPH TYPE g SET OPTIONS(a=1)",
                "ERROR: ALTER PROPERTY GRAPH TYPE is not supported [at 1:7]",
                "ALTER PROPERTY GRAPH TYPE is not supported at [1:7]",
            ),
            (
                "ALTER PROPERTY GRAPH TYPE SET OPTIONS(a=1)",
                "ERROR: Syntax error: Unexpected keyword SET [at 1:27]",
                "Syntax error: Unexpected keyword SET at [1:27]",
            ),
            (
                "ALTER PROPERTY GRAPH g SET OPTIONS(a=1)",
                "ERROR: ALTER PROPERTY GRAPH is not supported [at 1:7]",
                "ALTER PROPERTY GRAPH is not supported at [1:7]",
            ),
            (
                "UNDROP PROPERTY GRAPH TYPE g",
                "ERROR: UNDROP PROPERTY GRAPH TYPE is not supported [at 1:8]",
                "UNDROP PROPERTY GRAPH TYPE is not supported at [1:8]",
            ),
            (
                "UNDROP PROPERTY GRAPH TYPE",
                "ERROR: UNDROP PROPERTY GRAPH is not supported [at 1:8]",
                "UNDROP PROPERTY GRAPH is not supported at [1:8]",
            ),
            (
                "UNDROP PROPERTY GRAPH TYPE.a",
                "ERROR: UNDROP PROPERTY GRAPH is not supported [at 1:8]",
                "UNDROP PROPERTY GRAPH is not supported at [1:8]",
            ),
            (
                "CREATE SNAPSHOT PROPERTY GRAPH TYPE g CLONE u",
                "ERROR: CREATE SNAPSHOT PROPERTY GRAPH TYPE is not supported [at 1:17]",
                "CREATE SNAPSHOT PROPERTY GRAPH TYPE is not supported at [1:17]",
            ),
            (
                "CREATE SNAPSHOT PROPERTY GRAPH g CLONE u",
                "ERROR: CREATE SNAPSHOT PROPERTY GRAPH is not supported [at 1:17]",
                "CREATE SNAPSHOT PROPERTY GRAPH is not supported at [1:17]",
            ),
        ],
        MEASURED_BY_DRY_RUN,
    );
}

#[test]
fn a_property_graph_named_type_drops_like_any_other_name() {
    for (sql, reply) in [
        (
            "DROP PROPERTY GRAPH TYPE",
            "PropertyGraph \"TYPE\" must be qualified with a dataset \
             (e.g. dataset.property_graph).",
        ),
        ("DROP PROPERTY GRAPH type.foo", "accepted outright"),
    ] {
        assert!(
            parse(sql).is_ok(),
            "the service takes `{sql}` all the way to its resolver, whose reply is `{reply}` — \
             a complaint about the *name* and never about the word TYPE, which is what says \
             the parse got through with TYPE read as the graph's own name.\n\
             {MEASURED_BY_DRY_RUN}",
        );
    }
}
