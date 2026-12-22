use crate::entry_points::error;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{parse, parse_expression, parse_script, parse_type};

#[test]
fn only_a_script_may_be_empty() {
    for sql in ["", "   ", "  \n\n"] {
        assert_eq!(
            [
                error(parse(sql)),
                error(parse_type(sql)),
                error(parse_expression(sql))
            ],
            ["statement", "type", "expression"]
                .map(|root| format!("Syntax error: Unexpected end of {root} at [1:1]"))
        );
    }
    for (sql, at) in [("", "[0-0]"), ("   ", "[3-3]")] {
        assert_eq!(
            parse_script(sql).unwrap().debug_string(sql),
            format!("Script {at} []\n  StatementList {at} []\n")
        );
    }
}
