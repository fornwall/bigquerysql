use crate::support::{assert_parse_error_messages_and_bigquery, assert_parses};
use bigquerysql::parse;

const MEASURED_BY_DRY_RUN: &str = "Verified against BigQuery by dry run";

#[test]
fn create_connection_parses_with_the_modifiers_the_dedicated_production_takes() {
    for (sql, reply) in [
        (
            "CREATE CONNECTION c",
            "connection name \"c\" cannot be resolved: cannot determine project name or \
             location.",
        ),
        (
            "CREATE CONNECTION c OPTIONS(description='x')",
            "connection name \"c\" cannot be resolved: cannot determine project name or \
             location.",
        ),
        (
            "CREATE CONNECTION IF NOT EXISTS c",
            "connection name \"c\" cannot be resolved: cannot determine project name or \
             location.",
        ),
        (
            "CREATE OR REPLACE CONNECTION c",
            "CREATE OR REPLACE CONNECTION is not supported",
        ),
        (
            "CREATE OR REPLACE CONNECTION IF NOT EXISTS c",
            "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION. \
             at [1:1]",
        ),
        (
            "CREATE CONNECTION `us.probe_conn`",
            "CREATE CONNECTION must specify a type",
        ),
        (
            "CREATE CONNECTION a.b.c OPTIONS(description='x')",
            "CREATE CONNECTION must specify a type",
        ),
        (
            "DROP CONNECTION c",
            "connection name \"c\" cannot be resolved: cannot determine project name or \
             location.",
        ),
        (
            "DROP CONNECTION IF EXISTS `us.no_such_conn`",
            "accepted outright",
        ),
    ] {
        let parsed = parse(sql);
        assert!(
            parsed.is_ok(),
            "`{sql}` parses on the service — its reply `{reply}` is analysis-level or an \
             outright accept, and the `@@@@` sentinel probe turns it into a syntax error. \
             Upstream's create_connection_statement is a dedicated production, not the \
             generic-entity rule, and this parser keeps that shape.\n{MEASURED_BY_DRY_RUN}\n\
             Got: {parsed:?}",
        );
    }
}

#[test]
fn create_connection_takes_no_entity_body_and_one_options_list() {
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE CONNECTION c AS JSON '{}'",
                "ERROR: Syntax error: Expected end of input but got keyword AS [at 1:21]",
                "Syntax error: Expected end of input but got keyword AS at [1:21]",
            ),
            (
                "CREATE CONNECTION c OPTIONS(description='x'), OPTIONS(x=1)",
                "ERROR: Syntax error: Expected end of input but got \",\" [at 1:45]",
                "Syntax error: Expected end of input but got \",\" at [1:45]",
            ),
        ],
        &format!(
            "The input steps outside the dedicated CREATE CONNECTION production, and the \
                 service answers with the syntax error of the statement having already ended — \
                 the AS body belongs to the generic-entity rule, which CONNECTION does not \
                 route through.\n{MEASURED_BY_DRY_RUN}",
        ),
    );
}

#[test]
fn ddl_connection_clauses_parse_property_lists() {
    assert_parses(&[
        "CREATE TABLE t (a INT64) WITH CONNECTION (k1 = 'v1', k2 = 'v2')",
        "EXPORT DATA WITH CONNECTION (k1 = 'v1') OPTIONS (x = 1) AS SELECT 1",
    ]);
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE EXTERNAL SCHEMA foo WITH CONNECTION () OPTIONS ()",
                "ERROR: Syntax error: Unexpected \")\" [at 1:45]",
                "Syntax error: Unexpected \")\" at [1:45]",
            ),
            (
                "CREATE TABLE sq_scratch.t2 (a INT64) WITH CONNECTION (k1)",
                "ERROR: Syntax error: Expected \"=\" but got \")\" [at 1:57]",
                "Syntax error: Expected \"=\" but got \")\" at [1:57]",
            ),
            (
                "CREATE TABLE sq_scratch.t2 (a INT64) WITH CONNECTION (k1 = 'v1',)",
                "ERROR: Syntax error: Unexpected \")\" [at 1:65]",
                "Syntax error: Unexpected \")\" at [1:65]",
            ),
        ],
        "Dry runs against bigquerytest-503519 on 2026-09-27: the service now parses a property \
         list in every WITH CONNECTION clause and then fails each such request with an internal \
         error, so only the syntax errors inside the list are evidence",
    );
}
