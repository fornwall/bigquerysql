use bigquerysql::analyze_statements;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalyzeOptions, QueryParameters, SimpleCatalog, Type};

#[test]
fn analyzes_each_statement_against_the_whole_input() {
    let catalog = SimpleCatalog::new();
    let sql = "SELECT 1;\nSELECT missing;\nSELECT 3";
    let mut analyses = analyze_statements(sql, &catalog, &AnalyzeOptions::default());

    let first = analyses
        .next_analysis()
        .expect("the first statement parses")
        .expect("there is a first statement");
    assert!(first.statement().debug_string().starts_with("QueryStmt"));
    assert_eq!(analyses.resume_offset(), 9);
    assert!(!analyses.at_end_of_input());

    let err = analyses
        .next_analysis()
        .expect_err("the second statement fails analysis");
    assert_eq!(
        err.upstream_string(),
        "ERROR: Unrecognized name: missing [at 2:8]"
    );
    assert!(!analyses.at_end_of_input());
    assert!(
        analyses
            .next_analysis()
            .expect("an analysis error ends the iterator")
            .is_none()
    );
    assert!(analyses.next().is_none(), "the Iterator API is fused too");
}

#[test]
fn caller_options_are_snapshotted_for_the_whole_walk() {
    let catalog = SimpleCatalog::new();
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("first", Type::Int64),
        ("second", Type::String),
    ]));
    let analyses = analyze_statements("SELECT @first; SELECT @second", &catalog, &options)
        .collect::<Result<Vec<_>, _>>()
        .expect("both declared parameters resolve");

    assert_eq!(analyses.len(), 2);
    assert!(
        analyses[0]
            .statement()
            .debug_string()
            .contains("Parameter(@first) [INT64]")
    );
    assert!(
        analyses[1]
            .statement()
            .debug_string()
            .contains("Parameter(@second) [STRING]")
    );
}

#[test]
fn a_parse_error_is_terminal_too() {
    let catalog = SimpleCatalog::new();
    let mut analyses = analyze_statements(
        "SELECT 1; SELECT ); SELECT 3",
        &catalog,
        &AnalyzeOptions::default(),
    );

    assert!(matches!(analyses.next(), Some(Ok(_))));
    assert!(matches!(analyses.next(), Some(Err(_))));
    assert!(analyses.next().is_none());
}
