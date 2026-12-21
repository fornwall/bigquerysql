use super::{assert_cases, catalog, tree, tree_with};
use bigquerysql::{AnalyzeOptions, Column, QueryParameters, SimpleCatalog, SimpleTable, Type};

#[test]
fn aggregation_threshold_may_take_privacy_configuration_from_table_metadata() {
    let private = SimpleCatalog::new().with_table(
        SimpleTable::new(
            "private",
            vec![
                Column::new("uid", Type::Int64),
                Column::new("value", Type::Int64),
            ],
        )
        .with_anonymization_user_id_column("uid"),
    );
    assert_cases(
        |sql| tree(&private, sql),
        "
        SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM private
        WITH q AS (SELECT uid FROM private) SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM q
        WITH q AS (SELECT uid FROM private), r AS (SELECT uid FROM q) SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM r
        SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (WITH q AS (SELECT uid FROM private) SELECT uid FROM q)
        # An unreferenced WITH entry is not a read of the table.
        WITH q AS (SELECT uid FROM private) SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (SELECT 1 AS uid)
          SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy or specify threshold and privacy_unit_column options.
        SELECT WITH AGGREGATION_THRESHOLD COUNT(*) FROM (WITH q AS (SELECT uid FROM private), r AS (SELECT 1 AS uid) SELECT uid FROM r)
          SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy or specify threshold and privacy_unit_column options.
        ",
    );
}

/// A statement that makes `call` in a differentially private SELECT list.
pub(crate) fn call(call: &str) -> String {
    format!(
        "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
         max_groups_contributed=1, privacy_unit_column=uid) {call} \
         FROM UNNEST([STRUCT(1 AS uid, 2.0 AS d)])"
    )
}

#[test]
fn a_report_format_refusal_needs_every_signature_to_refuse() {
    for (call, is_the_refusal) in [
        ("COUNT(*, report_format => 'JSON')", true),
        ("COUNT(uid, report_format => 'PROTO')", true),
        ("SUM(uid, report_format => 'JSON')", true),
        (
            "AVG(d, contribution_bounds_per_group => (0, 1), report_format => 'PROTO')",
            true,
        ),
        ("PERCENTILE_CONT(d, 0.5, report_format => 'JSON')", true),
        ("COUNT(*, epsilon => 0.5)", false),
        ("SUM('x')", false),
    ] {
        let error = tree(&catalog(), &self::call(call)).unwrap_err();
        let sentence = error.message();
        assert_eq!(
            bigquerysql::dialect::is_report_format_error(sentence),
            is_the_refusal,
            "{sentence}",
        );
    }
}

#[test]
fn dp_var_pop_stddev_pop_and_approx_aggregates_are_not_found() {
    for registered_or_absent in ["sum", "count_star", "percentile_cont", "max"] {
        assert!(
            !bigquerysql::dialect::is_unregistered_differential_privacy_function(&format!(
                "Function not found: `$differential_privacy_{registered_or_absent}`"
            ))
        );
    }
}

#[test]
fn a_query_parameter_is_not_a_literal_privacy_option_value() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("eps", Type::Float64),
        ("n", Type::Int64),
    ]));
    assert_cases(
        |sql| tree_with(&catalog(), &options, sql),
        "
        SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = @eps, delta = 1e-5, privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)
          Differential privacy option epsilon must be a literal.
        SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = CAST(@eps AS FLOAT64), delta = 1e-5, privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)
          Differential privacy option epsilon must be a literal.
        SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon = 1.0, delta = @eps, privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)
          Differential privacy option delta must be a literal.
        SELECT WITH AGGREGATION_THRESHOLD OPTIONS(threshold = @n, privacy_unit_column = i) COUNT(*) FROM (SELECT 1 AS i)
          Aggregation threshold option must be an INT64 literal.
        ",
    );
}

pub(crate) fn catalog_with_a_privacy_policy() -> SimpleCatalog {
    let columns = || {
        vec![
            Column::new("uid", Type::Int64),
            Column::new("int64", Type::Int64),
            Column::new("string", Type::String),
        ]
    };
    SimpleCatalog::new()
        .with_table(SimpleTable::new("dp_v", columns()).with_anonymization_user_id_column("uid"))
        .with_table(SimpleTable::new("t", columns()))
}
