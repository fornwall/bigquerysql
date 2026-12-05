use crate::support::assert_parses;

#[test]
fn every_shape_load_data_admits_parses() {
    assert_parses(&[
        "LOAD DATA INTO t FROM FILES(uris=['u'])",
        "LOAD DATA INTO t FROM FILES(uris=['u']);",
        "load data into t from files(uris=['u'])",
        "LOAD DATA OVERWRITE t FROM FILES(uris=['u'])",
        "LOAD DATA INTO t FROM FILES()",
        "LOAD DATA INTO t.u FROM FILES(uris=['u'])",
        "LOAD DATA INTO t-u FROM FILES(uris=['u'])",
        "LOAD DATA INTO p-q.r.s FROM FILES(uris=['u'])",
        "LOAD DATA INTO TEMP TABLE t FROM FILES(uris=['u'])",
        "LOAD DATA INTO TEMPORARY TABLE t FROM FILES(uris=['u'])",
        "LOAD DATA OVERWRITE TEMP TABLE t FROM FILES(uris=['u'])",
        "LOAD DATA INTO TEMP FROM FILES(uris=['u'])",
        "LOAD DATA INTO TEMPORARY FROM FILES(uris=['u'])",
        "LOAD DATA INTO t (a INT64) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t (a INT64, b STRING NOT NULL) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t PARTITIONS (x) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t OVERWRITE PARTITIONS (x) FROM FILES(uris=['u'])",
        "LOAD DATA OVERWRITE t OVERWRITE PARTITIONS (x) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t COLLATE 'und:ci' FROM FILES(uris=['u'])",
        "LOAD DATA INTO t PARTITION BY x FROM FILES(uris=['u'])",
        "LOAD DATA INTO t CLUSTER BY x FROM FILES(uris=['u'])",
        "LOAD DATA INTO t PARTITION BY x, y CLUSTER BY a, b FROM FILES(uris=['u'])",
        "LOAD DATA INTO t OPTIONS(a=1) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t PARTITION BY x CLUSTER BY y OPTIONS(a=1) FROM FILES(uris=['u'])",
        "LOAD DATA INTO t FROM FILES(uris=['u']) WITH PARTITION COLUMNS",
        "LOAD DATA INTO t FROM FILES(uris=['u']) WITH PARTITION COLUMNS (a INT64)",
        "LOAD DATA INTO t FROM FILES(uris=['u']) WITH CONNECTION c",
        "LOAD DATA INTO t FROM FILES(uris=['u']) WITH CONNECTION DEFAULT",
        "LOAD DATA INTO t FROM FILES(uris=['u']) WITH CONNECTION c.d.e",
        "LOAD DATA INTO t FROM FILES(a=1) WITH PARTITION COLUMNS WITH CONNECTION c",
        "LOAD DATA INTO `t u` FROM FILES(uris=['u'])",
    ]);
}
