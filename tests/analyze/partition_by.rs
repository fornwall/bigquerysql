use super::{
    assert_diverging_replies, assert_messages, assert_service_replies, assert_upstream_replies, err,
};

const PARTITION_SHAPE_PREFIX: &str = "PARTITION BY expression must be _PARTITIONDATE";

#[test]
fn a_ddl_pseudo_column_resolves_only_in_the_partitioning_clauses() {
    assert_upstream_replies(&[
        (
            "SELECT _PARTITIONTIME FROM t",
            "ERROR: Unrecognized name: _PARTITIONTIME [at 1:8]",
        ),
        (
            "CREATE TABLE t1 PARTITION BY _PARTITIONDATE AS SELECT _PARTITIONTIME AS a",
            "ERROR: Unrecognized name: _PARTITIONTIME [at 1:55]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY _PARTITIONDATE \
             OPTIONS(description=CAST(_PARTITIONDATE AS STRING))",
            "ERROR: Unrecognized name: _PARTITIONDATE [at 1:80]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY t1._PARTITIONDATE",
            "ERROR: Unrecognized name: t1 [at 1:40]",
        ),
        (
            "CREATE TABLE t1 (x INT64, _partitiontime TIMESTAMP) PARTITION BY _PARTITIONTIME",
            "ERROR: Column name _PARTITIONTIME is ambiguous [at 1:66]",
        ),
    ]);
}

#[test]
fn clustering_by_a_ddl_pseudo_column_is_refused() {
    const PSEUDO_DATE: &str = "ERROR: In the CLUSTER BY list, _partitiondate is not a regular \
                               column. Clustering by pseudo-columns is not supported";
    assert_upstream_replies(&[
        (
            "CREATE TABLE t1 (a INT64) CLUSTER BY _PARTITIONTIME, _PARTITIONDATE",
            "ERROR: In the CLUSTER BY list, _partitiontime is not a regular column. Clustering by \
             pseudo-columns is not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, s STRUCT<q INT64>) CLUSTER BY _PARTITIONDATE, s.q",
            PSEUDO_DATE,
        ),
        (
            "CREATE TABLE t1 (a ARRAY<INT64>) CLUSTER BY _PARTITIONDATE, a",
            PSEUDO_DATE,
        ),
        (
            "CREATE TABLE t1 (a BYTES) CLUSTER BY a, _PARTITIONDATE",
            PSEUDO_DATE,
        ),
        (
            "CREATE TABLE t1 (a INT64) CLUSTER BY _PARTITIONDATE \
             OPTIONS(description='x', description='y')",
            PSEUDO_DATE,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (b)) CLUSTER BY _PARTITIONDATE",
            PSEUDO_DATE,
        ),
        (
            "CREATE TABLE t1 (_partitiondate DATE) CLUSTER BY _PARTITIONDATE",
            "ERROR: Column name _PARTITIONDATE is ambiguous [at 1:50]",
        ),
    ]);
}

#[test]
fn a_volatile_call_is_not_a_constant_partitioning_expression() {
    // It clears the must-not-be-constant gate, leaving the shape rules to refuse it.
    assert!(
        err("CREATE TABLE tt (x INT64) PARTITION BY CAST(RAND() AS INT64)")
            .message()
            .starts_with(PARTITION_SHAPE_PREFIX)
    );
}

#[test]
fn a_partitioning_expression_may_not_read_a_table() {
    assert_messages(&[
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) CLUSTER BY (SELECT Key FROM KeyValue)",
            "CLUSTER BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT c1 FROM t1)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY c1 + (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT (SELECT Key FROM KeyValue))",
            "PARTITION BY expression cannot contain a table scan",
        ),
        (
            "CREATE TABLE t1 PARTITION BY (SELECT k FROM q) \
             AS (WITH q AS (SELECT 1 AS k) SELECT k AS c1 FROM q)",
            "PARTITION BY expression cannot contain a table scan",
        ),
    ]);
    // A scan-free subquery is still none of the shapes BigQuery lists.
    assert!(
        err("CREATE TABLE t1 (c1 INT64) PARTITION BY (WITH q AS (SELECT 1 AS k) SELECT k FROM q)")
            .message()
            .starts_with(PARTITION_SHAPE_PREFIX)
    );
}

#[test]
fn a_sample_partition_scope_restores_the_enclosing_clause() {
    // `TABLESAMPLE ... PARTITION BY` nests a partitioning scope; leaving it must restore the
    // enclosing clause, so these rows answer as the first one does.
    assert_messages(&[(
        "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
         TABLESAMPLE RESERVOIR (1 ROWS), KeyValue)",
        "PARTITION BY expression cannot contain a table scan",
    )]);
    const INTERNAL: &str = "An internal error occurred and the request could not be completed. \
                            ... Error: 80038528";
    assert_diverging_replies(&[
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
             TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue)",
            "PARTITION BY expression cannot contain a table scan at [1:128]",
            INTERNAL,
        ),
        (
            "CREATE TABLE t1 (c1 INT64) CLUSTER BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
             TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue)",
            "CLUSTER BY expression cannot contain a table scan at [1:126]",
            INTERNAL,
        ),
    ]);
    // A FROM sibling of the sampled scan lies outside every partitioning scope.
    assert_service_replies(&[(
        "SELECT * FROM (SELECT 1 AS z) AS s \
         TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue",
        "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
    )]);
}
