use super::{ACCEPTED, assert_outcomes_against};
use bigquerysql::{SimpleCatalog, catalog::SimpleModel};

#[test]
fn export_model_checks_names_then_connection_then_values_then_model() {
    let with_a_model = SimpleCatalog::new().with_model(SimpleModel::new(["ds", "m"]));
    assert_outcomes_against(
        &with_a_model,
        &[
            (
                "EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(zz_not_an_option = 1)",
                "unsupported option zz_not_an_option",
            ),
            (
                "EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(uri = 1)",
                "EXPORT MODEL statement does not support WITH CONNECTION clause.",
            ),
            (
                "EXPORT MODEL ds.no_such_model OPTIONS(uri = 1)",
                "Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:45]",
            ),
            (
                "EXPORT MODEL ds.no_such_model OPTIONS(uri = 'gs://b/m')",
                "Model not found: ds.no_such_model at [1:14]",
            ),
            (
                "EXPORT MODEL ds.no_such_model",
                "Model not found: ds.no_such_model at [1:14]",
            ),
            ("EXPORT MODEL ds.m", ACCEPTED),
            ("EXPORT MODEL ds.m OPTIONS(uri = 'gs://b/m')", ACCEPTED),
        ],
    );
}
