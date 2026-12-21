use crate::entry_points::error;
use bigquerysql::{parse_expression, parse_type};

#[test]
fn an_empty_input_is_no_type_and_no_expression() {
    assert_eq!(
        [error(parse_type("")), error(parse_expression(""))],
        ["type", "expression"]
            .map(|root| format!("Syntax error: Unexpected end of {root} at [1:1]"))
    );
}
