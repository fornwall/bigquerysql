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

#[test]
fn a_json_literal_nests_at_most_500_deep_in_a_query() {
    const TOO_DEEP: &str = "Max nesting of 500 has been exceeded while parsing JSON document";
    let deep = |depth: usize| format!("JSON '{}{}'", "[".repeat(depth), "]".repeat(depth));
    let outcome = |sql: &str| {
        analyze(sql, &catalog()).map_or_else(|error| error.to_string(), |_| String::new())
    };
    let literal = deep(501);
    // Measured, 2026-12-22.
    assert_eq!(outcome(&format!("SELECT {}", deep(500))), "");
    for sql in [
        format!("SELECT {literal}"),
        format!("SELECT {literal}, ARRAY_INCLUDES([true], true)"),
        format!("SELECT ARRAY_INCLUDES([{literal} IS NULL], true)"),
        format!("SELECT * EXCEPT (b) FROM (SELECT 1 AS a, {literal} AS b)"),
        format!("WITH a AS (SELECT {literal} AS b) SELECT 1"),
        format!("SELECT 1 AS a, 2 AS a, {literal} AS b"),
        format!("SELECT (SELECT AS STRUCT {literal} AS a).a.b"),
        format!("ASSERT {literal} IS NULL"),
    ] {
        assert_eq!(outcome(&sql), TOO_DEEP, "{}", sql.replace(&literal, "…"));
    }
    for sql in [
        format!("SELECT [{literal}]"),
        format!("SELECT STRUCT({literal})"),
        format!("CREATE VIEW d.v AS SELECT {literal} AS b"),
        format!("CREATE FUNCTION d.f() AS ({literal})"),
        format!("CREATE TABLE d.t (x JSON DEFAULT {literal})"),
    ] {
        assert_eq!(outcome(&sql), "", "{}", sql.replace(&literal, "…"));
    }
    assert_eq!(
        outcome(&format!("SELECT ARRAY_INCLUDES([true], true), {literal}")),
        "Function ARRAY_INCLUDES is not yet implemented."
    );
    assert_eq!(
        outcome(&format!("SELECT {literal}, JSON 'tru'")),
        "Invalid JSON literal: syntax error while parsing value - invalid literal; last read: \
         'tru' at [1:1019]"
    );
}
