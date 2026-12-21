use super::{
    ACCEPTED, assert_outcomes_against, assert_outcomes_with, catalog, udf_stub::StubFunction,
};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, catalog::UserDefinedFunctionSignature};

const PARTITION_SHAPE: &str = "PARTITION BY expression must be _PARTITIONDATE, \
    DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), \
    DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, \
    TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), \
    DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, \
    GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))";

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
