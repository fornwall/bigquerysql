use super::{assert_cases, catalog, tree};
use crate::stub_function::function;

#[test]
fn a_function_call_is_constant_but_not_a_range_partition_bound() {
    let catalog = catalog().with_function(function("sq_bound() INT64"));
    assert_cases(
        |sql| tree(&catalog, sql),
        "
        CREATE TABLE sq_scratch.rb_probe (x INT64) CLUSTER BY sq_bound()
          CLUSTER BY expression must not be constant at [1:55]
        CREATE TABLE sq_scratch.rb_probe (x INT64) PARTITION BY RANGE_BUCKET(x, GENERATE_ARRAY(sq_bound(), 100, 10))
          PARTITION BY expression must be _PARTITIONDATE, DATE(_PARTITIONTIME), DATE(<timestamp_column>), DATE(<datetime_column>), DATETIME_TRUNC(<datetime_column>, DAY/HOUR/MONTH/YEAR), a DATE column, TIMESTAMP_TRUNC(<timestamp_column>, DAY/HOUR/MONTH/YEAR), DATE_TRUNC(<date_column>, MONTH/YEAR), or RANGE_BUCKET(<int64_column>, GENERATE_ARRAY(<int64_value>, <int64_value>[, <int64_value>]))
        ",
    );
}
