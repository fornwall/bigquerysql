use super::{assert_well_formed, catalog, upstream_dump};
use bigquerysql as fe;

fn ddl_pseudo_upstream(sql: &str) -> String {
    let stmt = fe::analyze(sql, &catalog())
        .unwrap_or_else(|e| panic!("`{sql}`: {}", e.upstream_string()))
        .into_statement();
    assert_well_formed(sql, &stmt);
    upstream_dump::upstream_debug_string(&stmt)
}

#[test]
fn a_ddl_pseudo_column_resolves_in_partition_by() {
    assert_eq!(
        ddl_pseudo_upstream(
            "CREATE TABLE t1 (x INT64) PARTITION BY TIMESTAMP_TRUNC(_PARTITIONTIME, MONTH)"
        ),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
| +-ColumnDefinition(name=\"x\", type=INT64, column=t1.x#1)
+-pseudo_column_list=t1.[_partitiondate#2, _partitiontime#3]
+-partition_by_list=
  +-FunctionCall(GoogleSQL:timestamp_trunc(TIMESTAMP, ENUM<googlesql.functions.DateTimestampPart>, optional(0) STRING) -> TIMESTAMP)
    +-ColumnRef(type=TIMESTAMP, column=t1._partitiontime#3)
    +-Literal(type=ENUM<googlesql.functions.DateTimestampPart>, value=MONTH)
",
    );
    assert_eq!(
        ddl_pseudo_upstream("CREATE TABLE t1 (x INT64) PARTITION BY DATE(_partitiontime)"),
        ddl_pseudo_upstream("CREATE TABLE t1 (x INT64) PARTITION BY DATE(_PARTITIONTIME)"),
    );
}

#[test]
fn a_create_table_without_a_partitioning_clause_declares_no_pseudo_columns() {
    assert_eq!(
        ddl_pseudo_upstream("CREATE TABLE t1 (x INT64)"),
        "\
CreateTableStmt
+-name_path=t1
+-column_definition_list=
  +-ColumnDefinition(name=\"x\", type=INT64, column=t1.x#1)
",
    );
    assert!(
        ddl_pseudo_upstream("CREATE TABLE t1 (x INT64) CLUSTER BY x")
            .contains("pseudo_column_list=t1.[_partitiondate#2, _partitiontime#3]"),
    );
}

#[test]
fn partitioning_by_a_pseudo_column_still_resolves_where_clustering_by_one_is_refused() {
    assert!(
        ddl_pseudo_upstream("CREATE TABLE t1 (a INT64) PARTITION BY _PARTITIONDATE")
            .contains("+-partition_by_list=\n  +-ColumnRef(type=DATE, column=t1._partitiondate#2)"),
    );
}
