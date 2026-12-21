use super::{catalog, resolved};
use bigquerysql::ErrorKind;
use bigquerysql::analyze;

#[test]
fn a_parenthesized_query_resolves_as_the_query_inside_it() {
    assert_eq!(resolved("((SELECT 1 AS x))"), resolved("SELECT 1 AS x"));
    assert_eq!(
        resolved("SELECT a FROM ((SELECT 1 AS a))"),
        resolved("SELECT a FROM (SELECT 1 AS a)"),
    );
}

#[test]
fn deeply_nested_expression_subqueries_are_bounded_by_the_parser() {
    super::stack_budget::on_the_parser_stack_budget(|| {
        let nested =
            |depth: usize| format!("SELECT {}1{}", "(SELECT ".repeat(depth), ")".repeat(depth));
        assert_eq!(resolved(&nested(19)).matches("SubqueryExpr").count(), 19);
        assert_eq!(
            analyze(&nested(5_000), &catalog())
                .map_err(|error| error.kind())
                .err(),
            Some(ErrorKind::Parse)
        );
    });
}
