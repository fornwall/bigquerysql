use super::{assert_outcomes_with, resolved};
use bigquerysql::{AnalyzeOptions, Column, QueryParameters, SimpleCatalog, SimpleTable, Type};

#[test]
fn all_literal_array_constructor_folds_into_an_array_literal() {
    assert_eq!(
        resolved("SELECT ARRAY[1, 2, 3] AS a").trim_end(),
        resolved("SELECT [1, 2, 3] AS a").trim_end(),
    );
}

#[test]
fn array_type_diagnostics_keep_a_parameter_apart_from_a_column() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([(
        "test_param_string",
        Type::String,
    )]));
    let simple_types = SimpleCatalog::new().with_table(SimpleTable::new(
        "SimpleTypes",
        vec![Column::new("string", Type::String)],
    ));
    assert_outcomes_with(
        &simple_types,
        &options,
        &[(
            "SELECT [string, @test_param_string, 1] FROM SimpleTypes",
            "Array elements of types {INT64, STRING, STRING} do not have a common \
             supertype at [1:8]",
        )],
    );
}
