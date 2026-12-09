use crate::support::assert_parse_errors;

#[test]
fn transaction_statement_errors_are_parse_not_unsupported() {
    assert_parse_errors(&[
        (
            "BEGIN TRANSACTION ISOLATION LEVEL One Two Three",
            "Syntax error: Expected end of input but got identifier \"Three\" at [1:43]",
        ),
        (
            "BEGIN ISOLATION",
            "Syntax error: Expected keyword LEVEL but got end of statement at [1:16]",
        ),
        (
            "COMMIT WORK",
            "Syntax error: Expected end of input but got identifier \"WORK\" at [1:8]",
        ),
        (
            "rollback work",
            "Syntax error: Expected end of input but got identifier \"work\" at [1:10]",
        ),
        (
            "begin\nend",
            "Syntax error: Expected end of input but got keyword END at [2:1]",
        ),
    ]);
}
