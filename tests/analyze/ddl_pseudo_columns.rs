use super::err;

fn ddl_pseudo_err(sql: &str) -> String {
    err(sql).upstream_string()
}

#[test]
fn a_ddl_pseudo_column_resolves_nowhere_but_the_partitioning_clauses() {
    for (sql, reply) in [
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
    ] {
        assert_eq!(ddl_pseudo_err(sql), reply, "for `{sql}`");
    }
}

#[test]
fn a_declared_column_makes_a_ddl_pseudo_column_ambiguous() {
    assert_eq!(
        ddl_pseudo_err(
            "CREATE TABLE t1 (x INT64, _partitiontime TIMESTAMP) PARTITION BY _PARTITIONTIME"
        ),
        "ERROR: Column name _PARTITIONTIME is ambiguous [at 1:66]",
    );
}

#[test]
fn clustering_by_a_ddl_pseudo_column_is_refused_in_the_services_words() {
    const PSEUDO_DATE: &str = "In the CLUSTER BY list, _partitiondate is not a regular column. \
                               Clustering by pseudo-columns is not supported";
    for (sql, reply) in [
        (
            "CREATE TABLE t1 (a INT64) CLUSTER BY _PARTITIONTIME, _PARTITIONDATE",
            "In the CLUSTER BY list, _partitiontime is not a regular column. Clustering by \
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
    ] {
        assert_eq!(
            ddl_pseudo_err(sql),
            format!("ERROR: {reply}"),
            "for `{sql}`"
        );
    }
    assert_eq!(
        ddl_pseudo_err("CREATE TABLE t1 (_partitiondate DATE) CLUSTER BY _PARTITIONDATE"),
        "ERROR: Column name _PARTITIONDATE is ambiguous [at 1:50]",
    );
}
