use crate::support::assert_parses;

#[test]
fn every_optional_clause_of_the_export_statements_parses() {
    assert_parses(&[
        "EXPORT DATA AS\nGRAPH g\nMATCH (a)\nRETURN 1 as x",
        "export model m",
        "export model m.n with connection c",
    ]);
}
