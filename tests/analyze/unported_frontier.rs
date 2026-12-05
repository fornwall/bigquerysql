use super::{assert_analysis_error, assert_service_replies, assert_unsupported, err, resolved};
use bigquerysql::{AnalysisKind, Error};

#[test]
fn a_check_constraint_is_rejected_rather_than_unsupported() {
    let Error::Analysis { message, kind, .. } = err("CREATE TABLE t1 (a INT64, CHECK (a > 0))")
    else {
        panic!("a CHECK constraint should be an analysis error");
    };
    assert_eq!(message, "CHECK constraints are not supported");
    assert_eq!(kind, AnalysisKind::FeatureNotEnabled);
}

#[test]
fn the_unported_create_table_clauses_stay_unsupported() {
    assert_unsupported(&[
        "CREATE TABLE t1 (x INT64, y INT64 AS (x + 1))",
        "CREATE TABLE t1 (x MAP<INT64, STRING>)",
    ]);
    assert!(
        err("CREATE TABLE sq_scratch.h (a INT64 HIDDEN)").is_unsupported(),
        "the cached BigQuery dry-run reply is `HIDDEN columns are not supported`; \
         execution and rejection ordering remain unverified",
    );
    assert!(
        resolved("CREATE TABLE t1 (x INT64) WITH CONNECTION sq_scratch.conn")
            .contains("connection: sq_scratch.conn"),
        "FEATURE_CREATE_TABLE_WITH_CONNECTION is open on the service — `CREATE OR REPLACE TABLE \
         sq_scratch.ct_conn (x INT64) WITH CONNECTION sq_scratch.c OPTIONS(description='d')` \
         dry-runs past the resolver to `BigLake config must have storage_uri specified …` \
         (2026-08-02)",
    );
}

#[test]
fn create_live_table_is_rejected_at_analyzer_rather_than_unsupported() {
    assert_analysis_error(&["CREATE LIVE TABLE t AS SELECT 1"]);
}

#[test]
fn the_other_alter_statements_and_actions_are_unsupported_at_analyzer() {
    assert_unsupported(&[
        "ALTER TABLE t REBUILD",
        "ALTER TABLE t SET AS JSON '{}'",
        "ALTER TABLE t ADD REPLICA r",
        "ALTER TABLE t DROP REPLICA r",
        "ALTER TABLE t ALTER REPLICA r SET OPTIONS(a = 1)",
        "ALTER VIEW v ADD REPLICA r",
        "ALTER SCHEMA s DROP REPLICA r",
    ]);
}

#[test]
fn statement_kinds_the_service_leaves_out_raise_its_sentence_at_the_statement() {
    for (sql, want) in [
        (
            "CREATE CONSTANT foo = 1",
            "CreateConstantStatement [at 1:1]",
        ),
        (
            "CREATE OR REPLACE CONSTANT foo = 1",
            "CreateConstantStatement [at 1:1]",
        ),
        ("CREATE SEQUENCE s", "CreateSequenceStatement [at 1:1]"),
        (
            "CREATE OR REPLACE SEQUENCE ds.s",
            "CreateSequenceStatement [at 1:1]",
        ),
        ("CREATE DATABASE db", "CreateDatabaseStatement [at 1:1]"),
        (
            "CLONE DATA INTO ds.tbl FROM ds.src",
            "CloneDataStatement [at 1:1]",
        ),
        ("RENAME TABLE a TO b", "RenameStatement [at 1:1]"),
        ("DEFINE TABLE t1 (a=1)", "DefineTableStatement [at 1:1]"),
        ("SHOW TABLES", "ShowStatement [at 1:1]"),
        ("SHOW TABLES like 'KitchenSync%'", "ShowStatement [at 1:1]"),
        ("DESCRIBE foo", "DescribeStatement [at 1:1]"),
        ("DESC foo", "DescribeStatement [at 1:1]"),
        ("DESCRIBE INDEX myindex", "DescribeStatement [at 1:1]"),
        ("EXPLAIN SELECT 1", "ExplainStatement [at 1:1]"),
        ("ANALYZE", "AnalyzeStatement [at 1:1]"),
        (
            "ANALYZE OPTIONS(p1=a1,p2=a2) KeyValue(key)",
            "AnalyzeStatement [at 1:1]",
        ),
        ("START BATCH", "StartBatchStatement [at 1:1]"),
        ("RUN BATCH", "RunBatchStatement [at 1:1]"),
        ("ABORT BATCH", "AbortBatchStatement [at 1:1]"),
        (
            "SET TRANSACTION READ ONLY",
            "SetTransactionStatement [at 1:1]",
        ),
        (
            "SET TRANSACTION ISOLATION LEVEL serializable",
            "SetTransactionStatement [at 1:1]",
        ),
        (
            "CREATE PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
            "CreatePrivilegeRestrictionStatement [at 1:1]",
        ),
        (
            "DROP PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
            "DropPrivilegeRestrictionStatement [at 1:1]",
        ),
        (
            "ALTER PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t RESTRICT TO ('x')",
            "AlterPrivilegeRestrictionStatement [at 1:1]",
        ),
        ("@{x=1} SHOW TABLES", "ShowStatement [at 1:8]"),
        (
            "@{x=1} CREATE CONSTANT c = 1",
            "CreateConstantStatement [at 1:8]",
        ),
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            format!("ERROR: Statement not supported: {want}"),
            "real_bigquery answers each of these dry runs with exactly that sentence at the \
             statement, a hint excluded (bigquerytest-503519, 2026-11-07), so the kind is outside \
             the service's supported set rather than the porting frontier an `Unsupported` claims",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
    }
}

#[test]
fn set_assignments_are_unsupported_at_analyzer() {
    assert_unsupported(&["SET x = 1", "SET (a, b) = (1, 2)", "SET @@s = 1"]);
}

#[test]
fn a_set_of_a_query_parameter_is_the_one_assignment_form_the_service_refuses() {
    let e = err("SET @p = 1");
    assert_eq!(
        e.upstream_string(),
        "ERROR: Statement not supported: ParameterAssignment [at 1:1]",
        "the service answers exactly that (dry run against bigquerytest-503519 on 2026-08-10), \
         where it accepts every other `SET` form — `SET x = 1`, `SET (a, b) = (1, 2)` and `SET \
         @@dataset_id = 'sq_scratch'` all run. The position makes the refusal a resolver gate \
         rather than the porting frontier an `Unsupported` would claim",
    );
    assert!(
        matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
        "{e:?}",
    );
}

#[test]
fn dynamic_sql_is_still_unsupported_at_analyzer() {
    assert_unsupported(&["EXECUTE IMMEDIATE 'select 1' INTO a USING 1 AS x"]);
}

#[test]
fn call_is_resolved_and_answers_the_catalog_rather_than_the_frontier() {
    assert_service_replies(&[("CALL p(1)", "Procedure is not found: p at [1:6]")]);
}

#[test]
fn the_three_alter_objects_the_service_lacks_raise_the_sentence_it_lacks_them_with() {
    for (sql, want) in [
        (
            "ALTER APPROX VIEW v SET OPTIONS(description = 'd')",
            "ERROR: Statement not supported: AlterApproxViewStatement [at 1:1]",
        ),
        (
            "ALTER APPROX VIEW IF EXISTS ds.v SET OPTIONS(description = 'd')",
            "ERROR: Statement not supported: AlterApproxViewStatement [at 1:1]",
        ),
        (
            "ALTER APPROX VIEW v ALTER COLUMN c SET OPTIONS(description = 'd')",
            "ERROR: Statement not supported: AlterApproxViewStatement [at 1:1]",
        ),
        (
            "ALTER DATABASE d SET OPTIONS(description = 'd')",
            "ERROR: Statement not supported: AlterDatabaseStatement [at 1:1]",
        ),
        (
            "ALTER DATABASE IF EXISTS d SET OPTIONS(description = 'd')",
            "ERROR: Statement not supported: AlterDatabaseStatement [at 1:1]",
        ),
        (
            "ALTER DATABASE d ADD COLUMN c INT64",
            "ERROR: Statement not supported: AlterDatabaseStatement [at 1:1]",
        ),
        (
            "ALTER SEQUENCE s SET OPTIONS(start_with = 1)",
            "ERROR: Statement not supported: AlterSequenceStatement [at 1:1]",
        ),
        (
            "ALTER SEQUENCE IF EXISTS s SET OPTIONS(start_with = 1)",
            "ERROR: Statement not supported: AlterSequenceStatement [at 1:1]",
        ),
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            want,
            "each of these dry-ran against bigquerytest-503519 on 2026-08-02 as exactly that \
             sentence, where ALTER VIEW, MATERIALIZED VIEW, SCHEMA, EXTERNAL SCHEMA, CONNECTION \
             and MODEL all reach the catalog instead. The position makes it a resolver gate rather \
             than the porting frontier an `Unsupported` would claim",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
    }
}

#[test]
fn module_and_import_raise_the_sentence_the_service_lacks_their_kinds_with() {
    for (sql, want) in [
        (
            "MODULE mymodule",
            "ERROR: Statement not supported: ModuleStatement [at 1:1]",
        ),
        (
            "MODULE a.b.c",
            "ERROR: Statement not supported: ModuleStatement [at 1:1]",
        ),
        (
            "MODULE mymodule OPTIONS(x=1)",
            "ERROR: Statement not supported: ModuleStatement [at 1:1]",
        ),
        (
            "IMPORT MODULE mymodule",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
        (
            "IMPORT MODULE a.b.c AS x",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
        (
            "IMPORT MODULE a.b.c INTO x",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
        (
            "IMPORT MODULE mymodule OPTIONS(a=1)",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
        (
            "IMPORT PROTO 'a.proto'",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
        (
            "IMPORT PROTO \"some/path/to/file.proto\"",
            "ERROR: Statement not supported: ImportStatement [at 1:1]",
        ),
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            want,
            "each of these dry-ran against bigquerytest-503519 on 2026-08-10 as exactly that \
             sentence — both IMPORT kinds answer ImportStatement, the node kind for either — \
             rather than the `The MODULEs feature is not supported` a MODULE past that gate would \
             draw, so BigQuery leaves both kinds out of the supported set",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
    }
}

#[test]
fn every_statement_kind_the_analyzer_lacks_is_one_some_statement_reaches() {
    let reaching: Vec<String> = [
        "ALTER ROW ACCESS POLICY p1 ON KeyValue RENAME TO p2",
        "ALTER ALL ROW ACCESS POLICIES ON KeyValue REVOKE FROM ALL",
        "ALTER APPROX VIEW v SET OPTIONS(description = 'd')",
        "ALTER DATABASE d SET OPTIONS(description = 'd')",
        "ALTER SEQUENCE s SET OPTIONS(start_with = 1)",
        "CREATE SNAPSHOT SCHEMA s CLONE u",
        "CREATE LIVE TABLE lt",
        "CREATE PROPERTY GRAPH TYPE g NODE TYPES ()",
        "IMPORT MODULE mymodule",
        "MODULE mymodule",
        "SET @p = 1",
        "ABORT BATCH",
        "ALTER PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t RESTRICT TO ('x')",
        "ANALYZE",
        "CLONE DATA INTO ds.tbl FROM ds.src",
        "CREATE CONSTANT foo = 1",
        "CREATE DATABASE db",
        "CREATE PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
        "CREATE SEQUENCE s",
        "DEFINE TABLE t1 (a=1)",
        "DESCRIBE foo",
        "DROP PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
        "EXPLAIN SELECT 1",
        "RENAME TABLE a TO b",
        "RUN BATCH",
        "SET TRANSACTION READ ONLY",
        "SHOW TABLES",
        "START BATCH",
    ]
    .iter()
    .map(|sql| err(sql).upstream_string())
    .collect();
    for kind in bigquerysql::dialect::STATEMENT_KINDS_THE_ANALYZER_LACKS {
        assert!(
            reaching
                .iter()
                .any(|answer| answer.contains(&format!("Statement not supported: {kind} "))),
            "{kind} is listed as a statement kind BigQuery's analyzer lacks, and no statement here \
             draws that answer — a row naming a kind nothing reaches has stopped describing a \
             product boundary. Answers seen: {reaching:?}",
        );
        assert!(
            !bigquerysql::dialect::analyzes_statement_kind(kind),
            "`Statement not supported: {kind}` is raised only for a kind the resolver builds no \
             statement for, so a row here without a measured refusal from the service would invent \
             a product boundary rather than report one",
        );
    }
    assert!(bigquerysql::dialect::analyzes_statement_kind(
        "AlterTableStatement"
    ));
}

#[test]
fn create_snapshot_schema_raises_the_sentence_the_service_lacks_it_with() {
    for sql in [
        "CREATE SNAPSHOT SCHEMA s CLONE u",
        "CREATE OR REPLACE SNAPSHOT SCHEMA s CLONE u",
        "CREATE SNAPSHOT SCHEMA IF NOT EXISTS s CLONE u OPTIONS(x=1)",
        "CREATE SNAPSHOT SCHEMA s CLONE u FOR SYSTEM_TIME AS OF TIMESTAMP '2026-01-01'",
    ] {
        let e = err(sql);
        assert_eq!(
            e.upstream_string(),
            "ERROR: Statement not supported: CreateSnapshotStatement [at 1:1]",
            "the service answers exactly that sentence for the plain, OR REPLACE, IF NOT EXISTS + \
             OPTIONS and FOR SYSTEM_TIME AS OF forms, so BigQuery parses the statement and its \
             resolver refuses the kind. The position makes it a resolver gate rather than the \
             porting frontier an `Unsupported` would claim",
        );
        assert!(
            matches!(&e, Error::Analysis { kind, .. } if *kind == AnalysisKind::ProductRestriction),
            "{sql}: {e:?}",
        );
    }
}
