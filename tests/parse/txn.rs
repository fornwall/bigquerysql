use crate::support::assert_parse_errors;

#[test]
fn transaction_statement_errors_are_parse_not_unsupported() {
    assert_parse_errors(&[
        "BEGIN TRANSACTION ISOLATION LEVEL One Two Three",
        "BEGIN ISOLATION",
        "COMMIT WORK",
        "rollback work",
        "begin\nend",
    ]);
}
