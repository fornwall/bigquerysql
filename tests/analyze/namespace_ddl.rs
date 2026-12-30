use super::{catalog, request};
use bigquerysql::Catalog;
use bigquerysql::catalog::{CatalogError, ConstantEvaluation, ConstantEvaluator};
use bigquerysql::resolved as r;

/// Evaluates every option that is no literal to the value it holds.
struct EvaluatesTo(r::Value);

impl Catalog for EvaluatesTo {
    fn evaluate_constant(
        &self,
        _value: &r::Expr,
        _evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogError> {
        Ok(ConstantEvaluation::Evaluated(self.0.clone()))
    }
}

#[test]
fn a_computed_option_of_a_dataset_follows_the_rules_of_its_value() {
    let billing = |name: &str| r::Value::String(name.into());
    for (sql, value, reply) in [
        (
            "CREATE SCHEMA s OPTIONS(max_time_travel_hours = 24 * 2)",
            r::Value::Int64(48),
            None,
        ),
        (
            "CREATE SCHEMA s OPTIONS(max_time_travel_hours = 5 + 0)",
            r::Value::Int64(5),
            Some(
                "Invalid max_time_travel_hours: The provided value \"5\" is outside the allowed \
                 range. Please use a value between \"48\" and \"168\", in multiples of 24.",
            ),
        ),
        (
            "CREATE SCHEMA s OPTIONS(default_table_expiration_days = 1 / 48)",
            r::Value::Float64(1.0 / 48.0),
            Some("Table expiration is less than 3600000ms"),
        ),
        (
            "CREATE SCHEMA s OPTIONS(storage_billing_model = CONCAT('LOGI', 'cal'))",
            billing("LOGIcal"),
            None,
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(max_time_travel_hours = IF(TRUE, NULL, 1))",
            r::Value::Null,
            None,
        ),
    ] {
        let error = request(sql, &EvaluatesTo(value)).err();
        assert_eq!(
            error.map(|error| error.to_string()).as_deref(),
            reply,
            "for `{sql}`"
        );
    }
}

#[test]
fn a_request_checks_the_schema_location_before_analysis() {
    for (sql, reply) in [
        (
            "  CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:3]",
        ),
        (
            "CREATE SCHEMA `bad name!` OPTIONS(location='nowhere')",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location='nowhere', description=1)",
            "Invalid location 'nowhere' at [1:1]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location=zz_ident, description=1)",
            "Unrecognized name: zz_ident; failed to set 'location' in OPTIONS() at [1:40]",
        ),
        (
            "CREATE SCHEMA sq_zz_s OPTIONS(location = CONCAT(US, 'x'))",
            "Unrecognized name: US; failed to set 'location' in OPTIONS() at [1:49]",
        ),
    ] {
        assert_eq!(
            request(sql, &catalog()).expect_err(sql).to_string(),
            reply,
            "for `{sql}`"
        );
    }
    for sql in [
        "CREATE SCHEMA sq_zz_s OPTIONS(location=NULL)",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='Us')",
        "CREATE SCHEMA sq_zz_s OPTIONS(location='northamerica-south1')",
    ] {
        request(sql, &catalog()).unwrap_or_else(|e| panic!("`{sql}` should be accepted: {e:?}"));
    }
}
