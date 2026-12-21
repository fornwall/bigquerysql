use super::{assert_outcomes, rejected};
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, dialect::UNANALYZED_STATEMENT_KINDS};

/// Statements of a kind BigQuery's analyzer lacks, with BigQuery's reply.
const LACKED_KINDS: &[(&str, &str)] = &[
    (
        "CREATE CONSTANT foo = 1",
        "Statement not supported: CreateConstantStatement at [1:1]",
    ),
    (
        "CREATE OR REPLACE CONSTANT foo = 1",
        "Statement not supported: CreateConstantStatement at [1:1]",
    ),
    (
        "CREATE SEQUENCE s",
        "Statement not supported: CreateSequenceStatement at [1:1]",
    ),
    (
        "CREATE OR REPLACE SEQUENCE ds.s",
        "Statement not supported: CreateSequenceStatement at [1:1]",
    ),
    (
        "CREATE DATABASE db",
        "Statement not supported: CreateDatabaseStatement at [1:1]",
    ),
    (
        "CLONE DATA INTO ds.tbl FROM ds.src",
        "Statement not supported: CloneDataStatement at [1:1]",
    ),
    (
        "RENAME TABLE a TO b",
        "Statement not supported: RenameStatement at [1:1]",
    ),
    (
        "DEFINE TABLE t1 (a=1)",
        "Statement not supported: DefineTableStatement at [1:1]",
    ),
    (
        "SHOW TABLES",
        "Statement not supported: ShowStatement at [1:1]",
    ),
    (
        "SHOW TABLES like 'KitchenSync%'",
        "Statement not supported: ShowStatement at [1:1]",
    ),
    (
        "DESCRIBE foo",
        "Statement not supported: DescribeStatement at [1:1]",
    ),
    (
        "DESC foo",
        "Statement not supported: DescribeStatement at [1:1]",
    ),
    (
        "DESCRIBE INDEX myindex",
        "Statement not supported: DescribeStatement at [1:1]",
    ),
    (
        "EXPLAIN SELECT 1",
        "Statement not supported: ExplainStatement at [1:1]",
    ),
    (
        "ANALYZE",
        "Statement not supported: AnalyzeStatement at [1:1]",
    ),
    (
        "ANALYZE OPTIONS(p1=a1,p2=a2) KeyValue(key)",
        "Statement not supported: AnalyzeStatement at [1:1]",
    ),
    (
        "START BATCH",
        "Statement not supported: StartBatchStatement at [1:1]",
    ),
    (
        "RUN BATCH",
        "Statement not supported: RunBatchStatement at [1:1]",
    ),
    (
        "ABORT BATCH",
        "Statement not supported: AbortBatchStatement at [1:1]",
    ),
    (
        "SET TRANSACTION READ ONLY",
        "Statement not supported: SetTransactionStatement at [1:1]",
    ),
    (
        "SET TRANSACTION ISOLATION LEVEL serializable",
        "Statement not supported: SetTransactionStatement at [1:1]",
    ),
    (
        "CREATE PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
        "Statement not supported: CreatePrivilegeRestrictionStatement at [1:1]",
    ),
    (
        "DROP PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t",
        "Statement not supported: DropPrivilegeRestrictionStatement at [1:1]",
    ),
    (
        "ALTER PRIVILEGE RESTRICTION ON SELECT (a) ON TABLE ds.t RESTRICT TO ('x')",
        "Statement not supported: AlterPrivilegeRestrictionStatement at [1:1]",
    ),
    (
        "@{x=1} SHOW TABLES",
        "Statement not supported: ShowStatement at [1:8]",
    ),
    (
        "@{x=1} CREATE CONSTANT c = 1",
        "Statement not supported: CreateConstantStatement at [1:8]",
    ),
    (
        "ALTER APPROX VIEW v SET OPTIONS(description = 'd')",
        "Statement not supported: AlterApproxViewStatement at [1:1]",
    ),
    (
        "ALTER APPROX VIEW IF EXISTS ds.v SET OPTIONS(description = 'd')",
        "Statement not supported: AlterApproxViewStatement at [1:1]",
    ),
    (
        "ALTER APPROX VIEW v ALTER COLUMN c SET OPTIONS(description = 'd')",
        "Statement not supported: AlterApproxViewStatement at [1:1]",
    ),
    (
        "ALTER DATABASE d SET OPTIONS(description = 'd')",
        "Statement not supported: AlterDatabaseStatement at [1:1]",
    ),
    (
        "ALTER DATABASE IF EXISTS d SET OPTIONS(description = 'd')",
        "Statement not supported: AlterDatabaseStatement at [1:1]",
    ),
    (
        "ALTER DATABASE d ADD COLUMN c INT64",
        "Statement not supported: AlterDatabaseStatement at [1:1]",
    ),
    (
        "ALTER SEQUENCE s SET OPTIONS(start_with = 1)",
        "Statement not supported: AlterSequenceStatement at [1:1]",
    ),
    (
        "ALTER SEQUENCE IF EXISTS s SET OPTIONS(start_with = 1)",
        "Statement not supported: AlterSequenceStatement at [1:1]",
    ),
    (
        "MODULE mymodule",
        "Statement not supported: ModuleStatement at [1:1]",
    ),
    (
        "MODULE a.b.c",
        "Statement not supported: ModuleStatement at [1:1]",
    ),
    (
        "MODULE mymodule OPTIONS(x=1)",
        "Statement not supported: ModuleStatement at [1:1]",
    ),
    (
        "IMPORT MODULE mymodule",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "IMPORT MODULE a.b.c AS x",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "IMPORT MODULE a.b.c INTO x",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "IMPORT MODULE mymodule OPTIONS(a=1)",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "IMPORT PROTO 'a.proto'",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "IMPORT PROTO \"some/path/to/file.proto\"",
        "Statement not supported: ImportStatement at [1:1]",
    ),
    (
        "CREATE SNAPSHOT SCHEMA s CLONE u",
        "Statement not supported: CreateSnapshotStatement at [1:1]",
    ),
    (
        "CREATE OR REPLACE SNAPSHOT SCHEMA s CLONE u",
        "Statement not supported: CreateSnapshotStatement at [1:1]",
    ),
    (
        "CREATE SNAPSHOT SCHEMA IF NOT EXISTS s CLONE u OPTIONS(x=1)",
        "Statement not supported: CreateSnapshotStatement at [1:1]",
    ),
    (
        "CREATE SNAPSHOT SCHEMA s CLONE u FOR SYSTEM_TIME AS OF TIMESTAMP '2026-01-01'",
        "Statement not supported: CreateSnapshotStatement at [1:1]",
    ),
    // BigQuery runs every other SET form; those are unsupported here.
    (
        "SET @p = 1",
        "Statement not supported: ParameterAssignment at [1:1]",
    ),
];

#[test]
fn a_statement_kind_bigquery_lacks_is_refused_at_the_statement() {
    assert_outcomes(LACKED_KINDS);
    for (sql, _) in LACKED_KINDS {
        assert_eq!(
            rejected(sql).kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
    }
}

#[test]
fn every_kind_the_analyzer_lacks_is_reached_by_some_statement() {
    let measured_elsewhere = [
        "ALTER ROW ACCESS POLICY p1 ON KeyValue RENAME TO p2",
        "ALTER ALL ROW ACCESS POLICIES ON KeyValue REVOKE FROM ALL",
        "CREATE LIVE TABLE lt",
        "CREATE PROPERTY GRAPH TYPE g NODE TYPES ()",
    ];
    let replies: Vec<String> = LACKED_KINDS
        .iter()
        .map(|(_, reply)| reply.to_string())
        .chain(measured_elsewhere.map(|sql| rejected(sql).to_string()))
        .collect();
    for kind in UNANALYZED_STATEMENT_KINDS {
        let sentence = format!("Statement not supported: {kind} at ");
        assert!(
            replies.iter().any(|reply| reply.starts_with(&sentence)),
            "no statement reaches {kind}"
        );
    }
}
