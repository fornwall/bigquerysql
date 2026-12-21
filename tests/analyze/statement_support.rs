use bigquerysql::dialect::UNANALYZED_STATEMENT_KINDS;

#[test]
fn every_kind_the_analyzer_lacks_is_reached_by_some_statement() {
    let cases = include_str!("statement_support.txt");
    for kind in UNANALYZED_STATEMENT_KINDS {
        let error = format!("Statement not supported: {kind} at ");
        assert!(cases.contains(&error), "no statement reaches {kind}");
    }
}
