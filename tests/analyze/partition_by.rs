use super::{
    ACCEPTED, assert_bigquery_restrictions, assert_outcomes_against, assert_outcomes_with, catalog,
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
fn range_partition_bounds_are_narrower_than_constant_expressions() {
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
