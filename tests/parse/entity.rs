use crate::support::{
    assert_parse_error_messages_and_bigquery, assert_parse_errors, assert_parses,
};
use bigquerysql::parse;

const MEASURED_BY_DRY_RUN: &str = "product::supports_generic_entity_type and \
     product::supports_generic_sub_entity_type are reconstructed from these dry-run replies and \
     from nothing else: googlesql_frontend ships no BigQuery object-type set to read a verdict \
     off";

#[test]
fn the_measured_bigquery_entity_types() {
    for (sql, reply) in [
        (
            "CREATE RESERVATION a.b",
            "Reservation name must be in the format: \
             [<project_id>.]region-<location>.<reservation_id>",
        ),
        (
            "CREATE RESERVATION_GROUP a.b",
            "Reservation Group name must be in the format: \
             [<project_id>.]region-<location>.<reservation_group_id>",
        ),
        (
            "CREATE CAPACITY a.b",
            "CapacityCommitment name must be in the format: \
             [<project_id>.]region-<location>.<capacity_commitment_id>",
        ),
        (
            "CREATE ASSIGNMENT a.b",
            "Assignment name must be in the format: \
             [<project_id>.]region-<location>.<reservation_id>.<assignment_id>",
        ),
        (
            "CREATE BI_CAPACITY a.b",
            "CREATE BI_CAPACITY is not supported at [1:1]",
        ),
        (
            "CREATE PROJECT a.b",
            "CREATE PROJECT is not supported at [1:1]",
        ),
        (
            "CREATE ORGANIZATION a.b",
            "CREATE ORGANIZATION is not supported at [1:1]",
        ),
        ("CREATE EXPLORE a.b", "EXPLORE DDL is not supported"),
        (
            "ALTER SCHEMA s ADD REPLICA r OPTIONS(a=b)",
            "Unknown option: a at [1:38]",
        ),
    ] {
        let parsed = parse(sql);
        assert!(
            parsed.is_ok(),
            "`{sql}` names an object type BigQuery's generic-entity rule has: the reply \
             `{reply}` complains about the name or the operation, never about the type word, \
             and the `@@@@` sentinel probe turns it into a syntax error.\n\
             {MEASURED_BY_DRY_RUN}\nGot: {parsed:?}",
        );
    }

    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE SEMANTIC_MODEL a.b",
                "ERROR: SEMANTIC_MODEL is not a supported object type [at 1:8]",
                "SEMANTIC_MODEL is not a supported object type at [1:8]",
            ),
            (
                "CREATE CAPACITY_COMMITMENT a.b",
                "ERROR: CAPACITY_COMMITMENT is not a supported object type [at 1:8]",
                "CAPACITY_COMMITMENT is not a supported object type at [1:8]",
            ),
            (
                "CREATE FOLDER a.b",
                "ERROR: FOLDER is not a supported object type [at 1:8]",
                "FOLDER is not a supported object type at [1:8]",
            ),
            (
                "ALTER SCHEMA s ADD LINK r OPTIONS(a=b)",
                "ERROR: LINK is not a supported nested object type [at 1:20]",
                "LINK is not a supported nested object type at [1:20]",
            ),
        ],
        &format!(
            "The input names an object type BigQuery's generic-entity rule lacks, and the \
                 service says so in the type word's own position rather than anywhere past \
                 it.\n{MEASURED_BY_DRY_RUN}",
        ),
    );
}

#[test]
fn every_generic_entity_the_parser_accepts() {
    assert_parses(&[
        "CREATE OR REPLACE RESERVATION a.b",
        "CREATE EXPLORE a.b OPTIONS(x=y) AS \"\"\"explore: e { }\"\"\"",
        "CREATE EXPLORE a.b AS 'body'",
        "CREATE PROJECT a.b",
        "DROP PROJECT a.b",
        "ALTER RESERVATION myProject.myReservation SET OPTIONS (a=b)",
        "ALTER RESERVATION IF EXISTS a.b SET OPTIONS (a=b)",
        "ALTER ORGANIZATION DROP CONSTRAINT foo",
        "ALTER PROJECT add.b SET OPTIONS (a=b)",
        "ALTER RESERVATION a.b SET AS JSON r'{\"k\\n1\" : \"v\"}'",
        "ALTER SCHEMA s ADD REPLICA IF NOT EXISTS r OPTIONS (a=b)",
        "ALTER SCHEMA s ADD REPLICA r1 OPTIONS (a=b), ADD REPLICA r2 OPTIONS (c=d)",
        "ALTER SCHEMA s DROP REPLICA IF EXISTS r",
        "ALTER SCHEMA s DROP REPLICA r1, DROP REPLICA r2",
    ]);
}

#[test]
fn every_generic_entity_the_parser_refuses() {
    assert_parse_errors(&[
        "ALTER TABLE t ADD DELETION POLICY (a)",
        "ALTER SCHEMA s ADD OPTIONS r",
        "ALTER SCHEMA s DROP OPTIONS r",
    ]);
}

#[test]
fn data_policy_statements_follow_bigquerys_data_policy_grammar() {
    const REMEASURED: &str = "Re-asked with --refresh against bigquerytest-503519 on 2026-09-27: \
         BigQuery now reads DATA_POLICY as a keyword with CREATE, ALTER and DROP rules of its \
         own, so a pathless ALTER, an action other than SET OPTIONS or SET CONDITION, and a \
         CREATE body are refused while the statement parses";
    for sql in [
        "CREATE DATA_POLICY dp",
        "CREATE DATA_POLICY IF NOT EXISTS dp",
        "CREATE OR REPLACE DATA_POLICY dp",
        "CREATE OR REPLACE DATA_POLICY IF NOT EXISTS dp",
        "CREATE DATA_POLICY dp OPTIONS(x=1)",
        "CREATE DATA_POLICY dp WITH CONDITION (TRUE)",
        "ALTER DATA_POLICY x SET OPTIONS(a=1)",
        "ALTER DATA_POLICY IF EXISTS x SET OPTIONS(a=1)",
        "ALTER DATA_POLICY x SET OPTIONS(a=1), SET OPTIONS(b=2)",
        "ALTER DATA_POLICY x SET CONDITION (TRUE)",
        "DROP DATA_POLICY x",
        "DROP DATA_POLICY IF EXISTS x",
    ] {
        let parsed = parse(sql);
        assert!(
            parsed.is_ok(),
            "`{sql}` parses on the service, which refuses it only in analysis.\n{REMEASURED}\n\
             Got: {parsed:?}",
        );
    }
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE DATA_POLICY dp AS JSON '{}'",
                "ERROR: AS clause is not supported for CREATE DATA_POLICY [at 1:23]",
                "AS clause is not supported for CREATE DATA_POLICY at [1:23]",
            ),
            (
                "CREATE DATA_POLICY dp OPTIONS(x=1) AS 'body'",
                "ERROR: AS clause is not supported for CREATE DATA_POLICY [at 1:36]",
                "AS clause is not supported for CREATE DATA_POLICY at [1:36]",
            ),
            (
                "CREATE DATA_POLICY dp WITH CONDITION TRUE",
                "ERROR: Syntax error: Expected \"(\" but got keyword TRUE [at 1:38]",
                "Syntax error: Expected \"(\" but got keyword TRUE at [1:38]",
            ),
            (
                "ALTER DATA_POLICY SET OPTIONS(a=1)",
                "ERROR: Syntax error: Unexpected keyword SET [at 1:19]",
                "Syntax error: Unexpected keyword SET at [1:19]",
            ),
            (
                "ALTER DATA_POLICY x RENAME TO y",
                "ERROR: Syntax error: Expected \".\" or keyword SET but got keyword RENAME [at 1:21]",
                "Syntax error: Expected \".\" or keyword SET but got keyword RENAME at [1:21]",
            ),
            (
                "ALTER DATA_POLICY x SET AS JSON '{}'",
                "ERROR: Syntax error: Expected keyword CONDITION or keyword OPTIONS but got keyword \
                 AS [at 1:25]",
                "Syntax error: Expected keyword CONDITION or keyword OPTIONS but got keyword AS at \
                 [1:25]",
            ),
        ],
        REMEASURED,
    );
}

#[test]
fn data_policy_heads_only_its_own_statements() {
    assert_parse_error_messages_and_bigquery(
        &[(
            "ALTER SCHEMA s ADD DATA_POLICY r OPTIONS(a=b)",
            "ERROR: Syntax error: Unexpected keyword DATA_POLICY [at 1:20]",
            "Syntax error: Unexpected keyword DATA_POLICY at [1:20]",
        )],
        "Re-asked with --refresh against bigquerytest-503519 on 2026-09-27: DATA_POLICY is a \
         keyword with CREATE, ALTER and DROP statements of its own",
    );
}
