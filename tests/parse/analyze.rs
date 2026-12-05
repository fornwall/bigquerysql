use crate::support::assert_parses;

#[test]
fn an_analyze_entry_carries_its_column_list_and_only_the_first_options_is_the_keyword() {
    assert_parses(&[
        "analyze my-project.ds.t(a)",
        "analyze OPTIONS(a=b) Options(a,b,c)",
        "analyze T, OPTIONS(a, b, c)",
    ]);
}
