use super::{catalog, err, resolved};
use bigquerysql::analyze;
use bigquerysql::{AnalysisKind, Error};

#[test]
fn an_assert_expression_must_be_bool_and_an_untyped_null_becomes_one() {
    for sql in [
        "ASSERT 5",
        "ASSERT (SELECT NULL)",
        "ASSERT CAST(NULL AS INT64)",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: ASSERT expression should return type BOOL, but returns INT64 [at 1:8]",
            "the position is the expression's, and `(SELECT NULL)` is INT64 because the \
             subquery is resolved before ASSERT asks for a BOOL: `{sql}`",
        );
    }
}

#[test]
fn a_with_recursive_inside_an_assert_is_refused_as_the_service_refuses_it() {
    let err = err(
        "ASSERT (WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q WHERE n < 3) \
         SELECT COUNT(*) FROM q) = 3",
    );
    assert!(
        matches!(&err, Error::Analysis { kind, message, .. }
            if *kind == AnalysisKind::ProductRestriction
                && message == "WITH RECURSIVE is only allowed at the top level of the SELECT, \
                    CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements."),
        "the dry run of 2026-08-01 answered that sentence, unpositioned, for this very \
         statement. Got {err:?}",
    );
    analyze(
        "ASSERT (WITH q AS (SELECT 1 AS n) SELECT COUNT(*) FROM q) = 1",
        &catalog(),
    )
    .expect("a non-recursive WITH inside an ASSERT is accepted, as the same dry run showed");
}

#[test]
fn a_parenthesized_query_resolves_as_the_query_inside_it() {
    assert_eq!(resolved("((SELECT 1 AS x))"), resolved("SELECT 1 AS x"));
    assert_eq!(
        resolved("SELECT a FROM ((SELECT 1 AS a))"),
        resolved("SELECT a FROM (SELECT 1 AS a)"),
    );
}

#[test]
fn a_deeply_nested_expression_is_an_analysis_error_not_a_crash() {
    let message =
        "Out of stack space due to deeply nested query expression during query resolution";
    for n in [200usize, 5_000, 200_000] {
        let sql = format!("SELECT 1{}", "+1".repeat(n));
        match analyze(&sql, &catalog()) {
            Err(Error::Analysis { message: m, .. }) if m == message => {}
            other => panic!("expected the stack-space Analysis error at n={n}, got {other:?}"),
        }
    }
}

#[test]
fn a_deep_field_access_path_is_an_analysis_error_not_a_crash() {
    let message =
        "Out of stack space due to deeply nested query expression during query resolution";
    for n in [200usize, 5_000, 200_000] {
        for (shape, sql) in [
            (
                "a path tail",
                format!("SELECT json_col{} FROM JSONTable", ".a".repeat(n)),
            ),
            (
                "a parenthesized base",
                format!("SELECT (json_col){} FROM JSONTable", ".a".repeat(n)),
            ),
            (
                "a subscript chain",
                format!("SELECT json_col{} FROM JSONTable", "['a']".repeat(n)),
            ),
            (
                "an UPDATE target's path tail",
                format!(
                    "UPDATE JSONTable SET json_col{} = 1 WHERE true",
                    ".a".repeat(n)
                ),
            ),
            (
                "an UPDATE target's subscript chain",
                format!(
                    "UPDATE JSONTable SET json_col{} = 1 WHERE true",
                    "['a']".repeat(n)
                ),
            ),
        ] {
            match analyze(&sql, &catalog()) {
                Err(Error::Analysis { message: m, .. }) if m == message => {}
                other => panic!(
                    "expected the stack-space Analysis error at n={n} for {shape}, got {other:?}"
                ),
            }
        }
    }
    assert!(
        resolved(&format!(
            "SELECT json_col{} FROM JSONTable",
            ".a".repeat(148)
        ))
        .contains("GetJsonField")
    );
}

#[test]
fn ordinary_nesting_stays_well_inside_the_resolution_depth_bound() {
    for sql in [
        format!("SELECT {}1{}", "(".repeat(38), ")".repeat(38)),
        format!("SELECT {}TRUE", "NOT ".repeat(38)),
        format!(
            "SELECT {}1{}",
            "CASE WHEN TRUE THEN ".repeat(38),
            " END".repeat(38)
        ),
        format!("SELECT {}1{}", "CAST(".repeat(38), " AS INT64)".repeat(38)),
        format!("SELECT 1{}", "+1".repeat(100)),
        format!("SELECT 1{}", "+1".repeat(149)),
        format!("SELECT TRUE{}", " AND TRUE".repeat(1_000)),
    ] {
        analyze(&sql, &catalog()).unwrap_or_else(|e| {
            panic!(
                "ordinary nesting should resolve, got {e:?} for `{}…`",
                &sql[..30]
            )
        });
    }
}

#[test]
fn deeply_nested_expression_subqueries_are_bounded_by_the_parser() {
    crate::stack_budget::on_the_parser_stack_budget(|| {
        let nested =
            |depth: usize| format!("SELECT {}1{}", "(SELECT ".repeat(depth), ")".repeat(depth));

        let shallow = analyze(&nested(19), &catalog())
            .expect("should analyze")
            .into_statement();
        assert_eq!(shallow.debug_string().matches("SubqueryExpr").count(), 19);

        assert!(matches!(
            analyze(&nested(5_000), &catalog()),
            Err(Error::Parse { .. })
        ));
    });
}
