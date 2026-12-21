use super::{
    ACCEPTED, assert_bigquery_restrictions, assert_divergences, assert_outcomes,
    assert_outcomes_against, assert_outcomes_with, assert_resolves, catalog,
    udf_stub::StubFunction,
};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, catalog::UserDefinedFunctionSignature};

const PARTITION_SHAPE: &str = "PARTITION BY expression must be _PARTITIONDATE, \
    DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
    DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
    GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

#[test]
fn a_ddl_pseudo_column_resolves_only_in_partitioning_clauses() {
    assert_outcomes(&[
        (
            "SELECT _PARTITIONTIME FROM t",
            "Unrecognized name: _PARTITIONTIME at [1:8]",
        ),
        (
            "CREATE TABLE t1 PARTITION BY _PARTITIONDATE AS SELECT _PARTITIONTIME AS a",
            "Unrecognized name: _PARTITIONTIME at [1:55]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY _PARTITIONDATE \
             OPTIONS(description=CAST(_PARTITIONDATE AS STRING))",
            "Unrecognized name: _PARTITIONDATE at [1:80]",
        ),
        (
            "CREATE TABLE t1 (x INT64) PARTITION BY t1._PARTITIONDATE",
            "Unrecognized name: t1 at [1:40]",
        ),
        (
            "CREATE TABLE t1 (x INT64, _partitiontime TIMESTAMP) PARTITION BY _PARTITIONTIME",
            "Column name _PARTITIONTIME is ambiguous at [1:66]",
        ),
    ]);
}

#[test]
fn clustering_by_a_ddl_pseudo_column_is_refused() {
    const PSEUDO_DATE: &str = "In the CLUSTER BY list, _partitiondate is not a regular \
                               column. Clustering by pseudo-columns is not supported";
    assert_outcomes(&[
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
        (
            "CREATE TABLE t1 (_partitiondate DATE) CLUSTER BY _PARTITIONDATE",
            "Column name _PARTITIONDATE is ambiguous at [1:50]",
        ),
    ]);
}

#[test]
fn a_volatile_call_is_not_a_constant_partitioning_expression() {
    // It clears the must-not-be-constant gate, leaving the shape rules to refuse it.
    assert_bigquery_restrictions(&[(
        "CREATE TABLE tt (x INT64) PARTITION BY CAST(RAND() AS INT64)",
        PARTITION_SHAPE,
    )]);
}

#[test]
fn a_partitioning_expression_may_not_read_a_table() {
    assert_outcomes(&[
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan at [1:58]",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) CLUSTER BY (SELECT Key FROM KeyValue)",
            "CLUSTER BY expression cannot contain a table scan at [1:56]",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT c1 FROM t1)",
            "PARTITION BY expression cannot contain a table scan at [1:57]",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY c1 + (SELECT Key FROM KeyValue)",
            "PARTITION BY expression cannot contain a table scan at [1:63]",
        ),
        (
            "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT (SELECT Key FROM KeyValue))",
            "PARTITION BY expression cannot contain a table scan at [1:66]",
        ),
        (
            "CREATE TABLE t1 PARTITION BY (SELECT k FROM q) \
             AS (WITH q AS (SELECT 1 AS k) SELECT k AS c1 FROM q)",
            "PARTITION BY expression cannot contain a table scan at [1:45]",
        ),
    ]);
    // A scan-free subquery is still none of the shapes BigQuery lists.
    assert_bigquery_restrictions(&[(
        "CREATE TABLE t1 (c1 INT64) PARTITION BY (WITH q AS (SELECT 1 AS k) SELECT k FROM q)",
        PARTITION_SHAPE,
    )]);
}

#[test]
fn a_sample_partition_scope_restores_the_enclosing_clause() {
    // `TABLESAMPLE ... PARTITION BY` nests a partitioning scope; leaving it must restore the
    // enclosing clause, so these rows answer as the first one does.
    assert_outcomes(&[(
        "CREATE TABLE t1 (c1 INT64) PARTITION BY (SELECT s.z FROM (SELECT 2 AS z) AS s \
         TABLESAMPLE RESERVOIR (1 ROWS), KeyValue)",
        "PARTITION BY expression cannot contain a table scan at [1:111]",
    )]);
    const INTERNAL: &str = "An internal error occurred and the request could not be completed. \
                            ... Error: 80038528";
    assert_divergences(&[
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
    assert_outcomes(&[(
        "SELECT * FROM (SELECT 1 AS z) AS s \
         TABLESAMPLE RESERVOIR (1 ROWS PARTITION BY s.z), KeyValue",
        "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
    )]);
}

#[test]
fn partition_by_shape_is_refused() {
    const CTAS_PARTITION: &str = "PARTITION BY expression must be DATE(<timestamp_column>), \
        DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE \
        column, TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
        DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
        GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";
    let shape = [
        "CREATE TABLE t (a INT64, b STRING) PARTITION BY b",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(y, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, y))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, (SELECT 100), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(RAND() * 100 AS INT64), 10))",
        "CREATE TABLE sq_scratch.rb_probe (f FLOAT64) PARTITION BY \
         RANGE_BUCKET(f, GENERATE_ARRAY(0.0, 100.0, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (n NUMERIC) PARTITION BY \
         RANGE_BUCKET(n, GENERATE_ARRAY(NUMERIC '0', NUMERIC '100', NUMERIC '10'))",
        "CREATE TABLE sq_scratch.rb_probe (bn BIGNUMERIC) PARTITION BY \
         RANGE_BUCKET(bn, GENERATE_ARRAY(BIGNUMERIC '0', BIGNUMERIC '100', BIGNUMERIC '10'))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0.0, 100.0, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10.0))",
        "CREATE TABLE sq_scratch.rb_probe (d DATE) PARTITION BY \
         RANGE_BUCKET(d, GENERATE_DATE_ARRAY(DATE '2020-01-01', DATE '2020-12-31', \
         INTERVAL 1 MONTH))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY RANGE_BUCKET(x, [0, 10, 20])",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_CONCAT([0, 10], [20]))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_REVERSE([0, 10, 20]))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, ARRAY_CONCAT(GENERATE_ARRAY(0, 50, 10), GENERATE_ARRAY(60, 100, 10)))",
        "CREATE TABLE sq_scratch.rb_probe (s STRING) PARTITION BY RANGE_BUCKET(s, ['a', 'b'])",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x + 1, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(ABS(x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(COALESCE(x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (f FLOAT64) PARTITION BY \
         RANGE_BUCKET(CAST(f AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) + 0",
    ];
    assert_bigquery_restrictions(&shape.map(|sql| (sql, PARTITION_SHAPE)));
    let ctas = [
        "CREATE TABLE t PARTITION BY b AS SELECT 'x' AS b",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10)) AS SELECT 1 AS x, 2 AS y",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x + 1, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
         RANGE_BUCKET(id, GENERATE_ARRAY(0, id, 10)) AS SELECT id FROM sq_scratch.gt_person",
    ];
    assert_bigquery_restrictions(&ctas.map(|sql| (sql, CTAS_PARTITION)));
}

#[test]
fn supported_partition_shapes_resolve() {
    assert_resolves(&[
        "CREATE TABLE t (d DATE) PARTITION BY d",
        "CREATE TABLE t (d DATE) PARTITION BY DATE_TRUNC(d, MONTH)",
        "CREATE TABLE t (ts TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(ts, DAY)",
        "CREATE TABLE t (dt DATETIME) PARTITION BY DATE(dt)",
        "CREATE TABLE t (d DATE) PARTITION BY d OPTIONS(require_partition_filter=true)",
        "CREATE TABLE sq_scratch.rb_probe (d DATE) PARTITION BY CAST(d AS DATE)",
        "CREATE TABLE sq_scratch.rb_probe (ts TIMESTAMP) PARTITION BY CAST(DATE(ts) AS DATE)",
        "CREATE TABLE sq_scratch.rb_probe (ts TIMESTAMP) PARTITION BY DATE(CAST(ts AS TIMESTAMP))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(-100, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, +100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 0x64, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY((0), 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 50 + 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(100 AS INT64), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(CAST('0' AS INT64), 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH('abc') * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, ARRAY_LENGTH([1, 2, 3]) * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(TRUE, 100, 200), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, EXTRACT(YEAR FROM CURRENT_DATE()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET((x), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(CAST(x AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(SAFE_CAST(x AS INT64), GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 NOT NULL) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 DEFAULT 1) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64 OPTIONS(description = 'd')) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(require_partition_filter = true)",
        "CREATE OR REPLACE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100)) AS SELECT 1 AS x",
        "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
         RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM sq_scratch.gt_person",
    ]);
}

#[test]
fn range_partition_values_are_not_folded() {
    // BigQuery folds the GENERATE_ARRAY bounds and judges their values; this analyzer judges
    // their shape only. `GENERATE_ARRAY(0, 100, 0)` is absent: BigQuery answers it with an
    // internal error.
    assert_divergences(&[
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, -10))",
            ACCEPTED,
            "Interval must be larger than 0 for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, 10))",
            ACCEPTED,
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(100, 0, -10))",
            ACCEPTED,
            "End must be larger than start for range partition.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 1000000, 1))",
            ACCEPTED,
            "The number of possible partitions for range partitioning is 1000000, exceeding the \
             limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 9223372036854775807, 1))",
            ACCEPTED,
            "The number of possible partitions for range partitioning is 9223372036854775807, \
             exceeding the limit of 10000.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, NULL, 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, CAST(NULL AS INT64), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, DIV(100, 0), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
    ]);
}

#[test]
fn range_partition_bounds_are_narrower_than_constant_expressions() {
    // BigQuery's bound slot admits only what its folder evaluates at analysis time, without
    // short-circuiting; this analyzer admits any non-volatile constant expression.
    assert_divergences(&[
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(SESSION_USER()), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, ERROR('x'), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, LENGTH(SESSION_USER()), 100), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, IF(FALSE, ERROR('x'), 100), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, 100 + 0 * LENGTH(SESSION_USER()), 10))",
            ACCEPTED,
            PARTITION_SHAPE,
        ),
    ]);
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    // BigQuery answers PARTITION_SHAPE.
    assert_outcomes_with(
        &catalog(),
        &declared,
        &[(
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, @p, 10))",
            ACCEPTED,
        )],
    );
    // A bound reading the query's clock folds; one reading SESSION_USER() does not.
    assert_resolves(&[
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, [100][OFFSET(0)], 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, INT64(JSON '100'), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, STRUCT(100 AS a).a, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, CASE WHEN TRUE THEN 100 ELSE 200 END, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, BIT_COUNT(b'\\x01') * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(FORMAT('%d', 100)) * 50, 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, UNIX_DATE(CURRENT_DATE()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, EXTRACT(YEAR FROM CURRENT_TIMESTAMP()), 10))",
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(FORMAT('%T', CURRENT_DATE())) * 10, 10))",
    ]);
    assert_bigquery_restrictions(&[(
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
         RANGE_BUCKET(x, GENERATE_ARRAY(0, LENGTH(GENERATE_UUID()), 10))",
        PARTITION_SHAPE,
    )]);
}

#[test]
fn a_function_call_is_constant_but_not_a_range_partition_bound() {
    let catalog = catalog().with_function(StubFunction::new(
        ["sq_bound"],
        vec![UserDefinedFunctionSignature {
            arguments: Vec::new(),
            result_type: Type::Int64,
        }],
    ));
    assert_outcomes_against(
        &catalog,
        &[
            (
                "CREATE TABLE sq_scratch.rb_probe (x INT64) CLUSTER BY sq_bound()",
                "CLUSTER BY expression must not be constant at [1:55]",
            ),
            (
                "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
                 RANGE_BUCKET(x, GENERATE_ARRAY(sq_bound(), 100, 10))",
                PARTITION_SHAPE,
            ),
        ],
    );
}

#[test]
fn unported_partition_refusals_are_accepted() {
    // The materialized view rule turns on whether the base table is partitioned, which
    // `SimpleTable` does not model.
    assert_divergences(&[(
        "CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY \
             RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM sq_scratch.gt_person",
        ACCEPTED,
        "Partitioned incremental materialized view must be created on top of partitioned \
             managed storage base table.",
    )]);
}

#[test]
fn partition_expiration_needs_a_time_partitioned_table() {
    // Measured 2026-12-05: the refusal follows every table option's evaluation and precedes
    // the value's sign, the field names and the clustering list.
    const TIME_PARTITIONED: &str =
        "partition_expiration_days in table OPTIONS is only supported for time partitioned tables.";
    const RANGE: &str = "PARTITION BY RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))";
    assert_bigquery_restrictions(&[
        (
            format!("CREATE TABLE t (x INT64) {RANGE} OPTIONS(partition_expiration_days = 1)"),
            TIME_PARTITIONED,
        ),
        (
            format!(
                "CREATE TABLE t {RANGE} OPTIONS(partition_expiration_days = 1) AS SELECT 1 AS x"
            ),
            TIME_PARTITIONED,
        ),
        (
            format!("CREATE TABLE t (x INT64) {RANGE} OPTIONS(partition_expiration_days = -1)"),
            TIME_PARTITIONED,
        ),
        (
            format!(
                "CREATE TABLE t (x INT64, `_PARTITIONTIME` INT64) {RANGE} \
                 OPTIONS(partition_expiration_days = 1)"
            ),
            TIME_PARTITIONED,
        ),
        (
            format!(
                "CREATE TABLE t (x INT64) {RANGE} CLUSTER BY x, x \
                 OPTIONS(partition_expiration_days = 1)"
            ),
            TIME_PARTITIONED,
        ),
        (
            format!(
                "CREATE TABLE t (x INT64) {RANGE} \
                 OPTIONS(partition_expiration_days = 1, rounding_mode = 'X')"
            ),
            "'X' is not a valid value; failed to set 'rounding_mode' in table OPTIONS",
        ),
    ]);
    assert_resolves(&[
        format!("CREATE TABLE t (x INT64) {RANGE} OPTIONS(partition_expiration_days = NULL)"),
        format!("CREATE TABLE t (x INT64) {RANGE} OPTIONS(require_partition_filter = TRUE)"),
        "CREATE TABLE t (ts TIMESTAMP) PARTITION BY TIMESTAMP_TRUNC(ts, HOUR) \
         OPTIONS(partition_expiration_days = 0.5)"
            .to_owned(),
    ]);
}

#[test]
fn partition_options_require_a_single_partition_by_expression() {
    assert_bigquery_restrictions(&[
        (
            "CREATE TABLE t (a DATE, b DATE) PARTITION BY a, b",
            "Only a single PARTITION BY expression is supported but found 2",
        ),
        (
            "CREATE TABLE t (a INT64) OPTIONS(require_partition_filter=true)",
            "require_partition_filter value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
        (
            "CREATE TABLE t OPTIONS(partition_expiration_days=1) AS SELECT 1 AS a",
            "partition_expiration_days value in table OPTIONS is only supported for a CREATE \
             TABLE statement with a PARTITION BY clause",
        ),
    ]);
}

#[test]
fn a_range_bucket_partition_lets_later_rules_report() {
    const CLUSTER_REPEAT: &str = "Field can only appear once in clustering fields. \
        Invalid field: x.";
    const SCHEMA_PARTITION: &str = "PARTITION BY expression must be _PARTITIONDATE, \
        DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
        DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
        TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
        DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
        GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";
    assert_outcomes(&[
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY x",
            ACCEPTED,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY UPPER(CAST(x AS STRING))",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, f FLOAT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY f",
            "CLUSTER BY expression may not be a floating point type at [1:123]",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, PRIMARY KEY (x)) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) OPTIONS(use_longest_match = true)",
            "Unsupported option 'use_longest_match' in table OPTIONS",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, `bad!name` STRING) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "Illegal field name: bad!name",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, `_file_x` INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "Invalid field name \"_file_x\". Field names are not allowed to start with the \
             (case-insensitive) prefixes _PARTITION, _TABLE_, _FILE_, _ROW_TIMESTAMP, __ROOT__, \
             _COLIDENTIFIER, and __DREMEL_PK_MERGED_STRUCT_",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, a ARRAY<INT64> NOT NULL) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10))",
            "NOT NULL cannot be applied to ARRAY field 'a'. NULL arrays are always stored as an \
             empty array.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe PARTITION BY \
             RANGE_BUCKET(id, GENERATE_ARRAY(0, 100, 10)) AS SELECT id FROM \
             sq_scratch.gt_person TABLESAMPLE RESERVOIR (1 ROWS)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64, y INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, y, 10)) CLUSTER BY x, x",
            SCHEMA_PARTITION,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, 10)) CLUSTER BY x, x",
            CLUSTER_REPEAT,
        ),
        (
            "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 100, -10)) CLUSTER BY x, x",
            CLUSTER_REPEAT,
        ),
    ]);
    // BigQuery folds the partition bounds to refuse too many partitions first.
    assert_divergences(&[(
        "CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY \
             RANGE_BUCKET(x, GENERATE_ARRAY(0, 1000000, 1)) CLUSTER BY x, x",
        CLUSTER_REPEAT,
        "The number of possible partitions for range partitioning is 1000000, exceeding \
             the limit of 10000.",
    )]);
}
