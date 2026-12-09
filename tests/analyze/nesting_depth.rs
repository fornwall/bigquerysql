use super::{assert_analysis_error, assert_outcomes, assert_resolves, catalog, resolved};
use bigquerysql::ErrorKind;
use bigquerysql::analyze;

const OUT_OF_STACK: &str =
    "Out of stack space due to deeply nested query expression during query resolution";

#[test]
fn a_parenthesized_query_resolves_as_the_query_inside_it() {
    assert_eq!(resolved("((SELECT 1 AS x))"), resolved("SELECT 1 AS x"));
    assert_eq!(
        resolved("SELECT a FROM ((SELECT 1 AS a))"),
        resolved("SELECT a FROM (SELECT 1 AS a)"),
    );
}

#[test]
fn a_deeply_nested_expression_is_an_analysis_error() {
    let cases: Vec<_> = [200, 5_000, 200_000]
        .into_iter()
        .map(|n| (format!("SELECT 1{}", "+1".repeat(n)), OUT_OF_STACK))
        .collect();
    assert_outcomes(&cases);
    assert_analysis_error(
        &cases
            .iter()
            .map(|(sql, _)| sql.as_str())
            .collect::<Vec<_>>(),
    );
}

#[test]
fn a_deep_field_access_path_is_an_analysis_error() {
    let mut cases = Vec::new();
    for n in [200, 5_000, 200_000] {
        for sql in [
            format!("SELECT json_col{} FROM JSONTable", ".a".repeat(n)),
            format!("SELECT (json_col){} FROM JSONTable", ".a".repeat(n)),
            format!("SELECT json_col{} FROM JSONTable", "['a']".repeat(n)),
            format!(
                "UPDATE JSONTable SET json_col{} = 1 WHERE true",
                ".a".repeat(n)
            ),
            format!(
                "UPDATE JSONTable SET json_col{} = 1 WHERE true",
                "['a']".repeat(n)
            ),
        ] {
            cases.push((sql, OUT_OF_STACK));
        }
    }
    assert_outcomes(&cases);
    assert_analysis_error(
        &cases
            .iter()
            .map(|(sql, _)| sql.as_str())
            .collect::<Vec<_>>(),
    );
    assert!(
        resolved(&format!(
            "SELECT json_col{} FROM JSONTable",
            ".a".repeat(148)
        ))
        .contains("GetJsonField")
    );
}

#[test]
fn ordinary_nesting_stays_inside_the_resolution_depth_bound() {
    let sqls = [
        format!("SELECT {}1{}", "(".repeat(38), ")".repeat(38)),
        format!("SELECT {}TRUE", "NOT ".repeat(38)),
        format!(
            "SELECT {}1{}",
            "CASE WHEN TRUE THEN ".repeat(38),
            " END".repeat(38)
        ),
        format!("SELECT {}1{}", "CAST(".repeat(38), " AS INT64)".repeat(38)),
        format!("SELECT 1{}", "+1".repeat(149)),
        format!("SELECT TRUE{}", " AND TRUE".repeat(1_000)),
    ];
    assert_resolves(&sqls);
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
