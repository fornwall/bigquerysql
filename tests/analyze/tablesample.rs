use super::catalog;
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, analyze_with};

#[test]
fn tablesample_takes_parameters_for_its_size_and_seed() {
    let options = AnalyzeOptions {
        query_parameters: QueryParameters::named([
            ("rows", Type::Int64),
            ("repeat", Type::Int64),
            ("percent", Type::Float64),
        ]),
        ..AnalyzeOptions::default()
    };
    // An integer parameter is a legal ROWS size and REPEATABLE seed, so only the method is refused.
    let refused = analyze_with(
        "SELECT x FROM t TABLESAMPLE RESERVOIR (@rows ROWS) REPEATABLE(@repeat)",
        &catalog(),
        &options,
    )
    .expect_err("BigQuery has neither the RESERVOIR method nor a REPEATABLE clause");
    assert_eq!(
        refused.to_string(),
        "Unsupported sampling method RESERVOIR for TABLESAMPLE."
    );

    let dump = analyze_with(
        "SELECT x FROM t TABLESAMPLE SYSTEM (@percent PERCENT)",
        &catalog(),
        &options,
    )
    .expect("a DOUBLE parameter is a legal percentage")
    .statement()
    .debug_string();
    assert!(dump.contains("size=Parameter(@percent, FLOAT64)"), "{dump}");
}
