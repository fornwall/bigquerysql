use super::{assert_cases, resolved, tree_with};
use crate::schema::table;
use bigquerysql::{AnalyzeOptions, QueryParameters, SimpleCatalog, Type};

#[test]
fn all_literal_array_constructor_folds_into_an_array_literal() {
    assert_eq!(
        resolved("SELECT ARRAY[1, 2, 3] AS a").trim_end(),
        resolved("SELECT [1, 2, 3] AS a").trim_end(),
    );
}

#[test]
fn array_type_diagnostics_keep_a_parameter_apart_from_a_column() {
    let options = AnalyzeOptions {
        query_parameters: QueryParameters::named([("test_param_string", Type::String)]),
        ..AnalyzeOptions::default()
    };
    let simple_types = SimpleCatalog::new().with_table(table("SimpleTypes", "string STRING"));
    assert_cases(
        |sql| tree_with(&simple_types, &options, sql),
        "
        SELECT [string, @test_param_string, 1] FROM SimpleTypes
          Array elements of types {INT64, STRING, STRING} do not have a common supertype at [1:8]
        ",
    );
}
