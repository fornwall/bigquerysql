use super::{assert_cases, catalog, tree_with};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

#[test]
fn a_non_string_grantee_is_refused_only_once_declared() {
    let sql = "GRANT SELECT ON TABLE KeyValue TO @p";
    let declared = AnalyzeOptions {
        query_parameters: QueryParameters::named([("p", Type::Int64)]),
        ..AnalyzeOptions::default()
    };
    assert_cases(
        |sql| tree_with(&catalog(), &declared, sql),
        "
        GRANT SELECT ON TABLE KeyValue TO @p
          Query parameters in the GRANTEE list must be STRING type at [1:35]
        ",
    );
    let undeclared = AnalyzeOptions {
        query_parameters: QueryParameters::undeclared_named(),
        ..AnalyzeOptions::default()
    };
    tree_with(&catalog(), &undeclared, sql).unwrap();
}
