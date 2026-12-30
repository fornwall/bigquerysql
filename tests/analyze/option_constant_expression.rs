use super::data_movement::Evaluates;
use super::{assert_cases, catalog, request, tree};
use crate::stub_function::function;
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::ConstantEvaluation;

#[test]
fn a_udf_call_is_refused_by_name() {
    let catalog = SimpleCatalog::new().with_function(function("sq_option() STRING"));

    assert_cases(
        |sql| tree(&catalog, sql),
        "
        CREATE TABLE opt_udf (a INT64) OPTIONS(description = sq_option())
          Found unsupported function call 'sq_option'; failed to evaluate 'description' in table OPTIONS
        CREATE TABLE opt_udf (a INT64) OPTIONS(kms_key_name = sq_option())
          Function not found: sq_option; failed to set 'kms_key_name' in OPTIONS() at [1:55]
        ",
    );
}

#[test]
fn no_query_rule_reaches_an_option_value() {
    // A query rule makes each value an error in a SELECT.
    const VALUES: &[&str] = &[
        "COLLATE('a', 'binary')",
        "IF(ARRAY_INCLUDES([1], 1), 'a', 'b')",
        "IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([1.0, 2.0]), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 'a', 'b')",
        "IF(SAFE.ASCII(b'a') = 97, 'a', 'b')",
        "IF(SAFE.JSON_VALUE('{\"a\":1}', '$.a') = '1', 'a', 'b')",
        "IF(COLLATE('a', 'und:ci') IS DISTINCT FROM 'b', 'a', 'b')",
    ];
    const SITES: &[&str] = &[
        "ALTER TABLE KeyValue ADD COLUMN zq_c STRING OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value (c STRING OPTIONS(description = VALUE))",
        "CREATE TABLE opt_value (c STRING) OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue SET OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description = VALUE)",
        "CREATE VIEW opt_view OPTIONS(description = VALUE) AS SELECT 1 AS x",
        "CREATE VIEW opt_view (x OPTIONS(description = VALUE)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW opt_mv OPTIONS(description = VALUE) AS SELECT Key FROM KeyValue",
        "CREATE SCHEMA opt_schema OPTIONS(description = VALUE)",
        "ALTER SCHEMA opt_schema SET OPTIONS(description = VALUE)",
        "CREATE FUNCTION opt_function() AS (1) OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value OPTIONS(description = VALUE) AS SELECT 1 AS x",
    ];
    for site in SITES {
        for value in VALUES {
            let sql = site.replace("VALUE", value);
            tree(&catalog(), &sql).unwrap_or_else(|error| panic!("`{sql}`: {error}"));
        }
    }
}

/// Dry runs of 2026-12-30.
#[test]
fn an_option_that_cannot_be_evaluated_precedes_a_repeated_one_and_the_rules_that_follow() {
    let failed = ConstantEvaluation::EvaluationError("division by zero: 1 / 0".into());
    let catalog = Evaluates(failed);
    for (statement, option, list) in [
        (
            "CREATE VIEW d.v OPTIONS(?) AS SELECT 1 AS x",
            "description",
            "table OPTIONS",
        ),
        (
            "ALTER VIEW d.v SET OPTIONS(?)",
            "description",
            "table OPTIONS",
        ),
        (
            "CREATE MATERIALIZED VIEW d.v OPTIONS(?) AS SELECT 1 AS x",
            "description",
            "materialized view OPTIONS",
        ),
        (
            "ALTER MATERIALIZED VIEW d.v SET OPTIONS(?)",
            "description",
            "materialized view OPTIONS",
        ),
        (
            "CREATE CONNECTION c OPTIONS(?)",
            "friendly_name",
            "Create Connection OPTIONS",
        ),
        (
            "CREATE EXTERNAL SCHEMA s OPTIONS(?)",
            "description",
            "schema OPTIONS",
        ),
        (
            "CREATE RESERVATION r OPTIONS(?)",
            "edition",
            "Create Reservation OPTIONS",
        ),
        (
            "ALTER CONNECTION us.c SET OPTIONS(?)",
            "friendly_name",
            "Alter Connection OPTIONS",
        ),
        (
            "CREATE ASSIGNMENT a OPTIONS(?)",
            "assignee",
            "Create Assignment OPTIONS",
        ),
    ] {
        let options = format!("{option} = CAST(1/0 AS STRING), {option} = 'a'");
        let error = request(&statement.replace('?', &options), &catalog).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("division by zero: 1 / 0; failed to evaluate '{option}' in {list}"),
            "{statement}"
        );
    }
}
