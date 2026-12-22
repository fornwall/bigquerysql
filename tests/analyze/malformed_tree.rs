//! Trees no statement resolves to, which the validator must refuse.

use super::analyzed_against;
use crate::stub_function::{StubFunction, function};
use bigquerysql::resolved::validate::{ViolationKind, validate};
use bigquerysql::resolved::visit::{Node, NodeMut, Visitable as _, VisitableMut as _};
use bigquerysql::resolved::{self as r, Function, FunctionKind};
use bigquerysql::types::Collation;
use bigquerysql::{Type, ast};
use std::sync::Arc;

/// Rewrites the one expression of `sql` that `mutate` answers `true` for and expects `expected`
/// from the validator.
#[track_caller]
fn assert_mutation_violates(
    sql: &str,
    expected: ViolationKind,
    mut mutate: impl FnMut(&mut r::Expr) -> bool,
) {
    let mut statement = analyzed_against(&crate::catalog(), sql);
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(expr) = node {
            changed += usize::from(mutate(expr));
        }
    });
    assert_eq!(changed, 1, "for `{sql}`");
    let violations = validate(&statement);
    let found = violations
        .iter()
        .any(|violation| violation.kind == expected);
    assert!(found, "for `{sql}`: {violations:?}");
}

/// [`assert_mutation_violates`] for the multi-level aggregate call in `sql`.
#[track_caller]
fn assert_multi_level_violates(
    sql: &str,
    expected: ViolationKind,
    mutate: impl Fn(&mut r::AggregateCall),
) {
    assert_mutation_violates(sql, expected, |expr| match expr {
        r::Expr::AggregateFunctionCall(call) if call.multi_level.is_some() => {
            mutate(call);
            true
        }
        _ => false,
    });
}

fn grouping(call: &mut r::AggregateCall) -> &mut r::AggregateGrouping {
    call.multi_level
        .as_deref_mut()
        .expect("a multi-level aggregate")
}

#[test]
fn multi_level_aggregate_arguments_see_only_grouped_outputs() {
    let sql = "SELECT SUM(SUM(x) GROUP BY MOD(x,2)) FROM UNNEST([1,2]) x";
    let input = analyzed_against(&crate::catalog(), sql)
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => {
                let r::Expr::AggregateFunctionCall(inner) =
                    &call.multi_level.as_ref()?.aggregate_list[0].expr
                else {
                    unreachable!()
                };
                Some(inner.args[0].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_multi_level_violates(sql, ViolationKind::ColumnNotVisible, |call| {
        call.args[0] = input.clone();
    });
}

#[test]
fn multi_level_grouping_keys_cannot_read_aggregate_outputs() {
    assert_multi_level_violates(
        "SELECT SUM(SUM(x) GROUP BY MOD(x,2)) FROM UNNEST([1,2]) x",
        ViolationKind::ColumnNotVisible,
        |call| {
            let grouping = grouping(call);
            grouping.group_by_list[0].expr = r::Expr::ColumnRef {
                column: grouping.aggregate_list[0].column.clone(),
                is_correlated: false,
            };
        },
    );
}

#[test]
fn multi_level_having_must_be_a_grouped_bool() {
    for (ty, expected) in [
        (Type::Int64, ViolationKind::TypeMismatch),
        (Type::Bool, ViolationKind::ColumnNotVisible),
    ] {
        assert_multi_level_violates(
            "CREATE VIEW v AS SELECT SUM(SUM(x) GROUP BY x HAVING SUM(x)>0) AS y \
             FROM UNNEST([1,2]) x",
            expected,
            |call| {
                grouping(call).having_expr = Some(Box::new(r::Expr::ColumnRef {
                    column: r::ResolvedColumn::new(1000, "missing", "predicate", ty.clone()),
                    is_correlated: false,
                }));
            },
        );
    }
}

#[test]
fn a_multi_level_aggregate_needs_keys_and_no_having_max() {
    const SQL: &str = "SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x";
    assert_multi_level_violates(
        SQL,
        ViolationKind::ContradictoryStatementModifiers,
        |call| {
            grouping(call).group_by_list.clear();
        },
    );
    assert_multi_level_violates(
        SQL,
        ViolationKind::ContradictoryStatementModifiers,
        |call| {
            let key = grouping(call).group_by_list[0].column.clone();
            call.having_modifier = Some(Box::new(r::AggregateHavingModifier {
                kind: ast::HavingModifierKind::Max,
                expr: r::Expr::ColumnRef {
                    column: key,
                    is_correlated: false,
                },
            }));
        },
    );
}

#[test]
fn multi_level_inner_computations_must_be_aggregates() {
    assert_multi_level_violates(
        "SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x",
        ViolationKind::MisplacedAggregate,
        |call| {
            let nested = &mut grouping(call).aggregate_list[0];
            let r::Expr::AggregateFunctionCall(inner) = &nested.expr else {
                unreachable!()
            };
            nested.expr = inner.args[0].clone();
        },
    );
}

#[test]
fn multi_level_aggregate_hints_cannot_read_columns() {
    assert_multi_level_violates(
        "SELECT SUM(SUM(x) GROUP @{abc=1} BY x) FROM UNNEST([1,2]) x",
        ViolationKind::InvalidOption,
        |call| {
            let grouping = grouping(call);
            grouping.hint_list[0].value = grouping.group_by_list[0].expr.clone();
        },
    );
}

#[test]
fn multi_level_grouping_keys_cannot_hold_aggregates() {
    assert_multi_level_violates(
        "SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x",
        ViolationKind::MisplacedAggregate,
        |call| {
            let grouping = grouping(call);
            grouping.group_by_list[0].expr = grouping.aggregate_list[0].expr.clone();
        },
    );
}

#[test]
fn a_cast_cannot_have_the_collation_of_another_type() {
    let sql = "INSERT INTO measured SELECT Key FROM KeyValue";
    assert_mutation_violates(sql, ViolationKind::TypeMismatch, |expr| match expr {
        r::Expr::Cast { collation, .. } => {
            *collation = Collation::UndCi;
            true
        }
        _ => false,
    });
}

#[test]
fn an_analytic_call_cannot_call_a_routine_without_window_support() {
    let sql = "SELECT SUM(x) OVER () AS r FROM t";
    assert_mutation_violates(sql, ViolationKind::TypeMismatch, |expr| match expr {
        r::Expr::AnalyticFunctionCall(call) => {
            call.function = Function::UserDefined(Arc::new(StubFunction {
                kind: FunctionKind::Aggregate,
                ..function("g(x INT64) INT64")
            }));
            true
        }
        _ => false,
    });
}

#[test]
fn a_recursive_term_has_the_columns_of_the_scan_in_order() {
    let sql = "WITH RECURSIVE t AS (SELECT 1 AS a, 'x' AS b UNION ALL \
               SELECT a + 1, b FROM t WHERE a < 2) SELECT * FROM t";
    let mut statement = analyzed_against(&crate::catalog(), sql);
    statement.for_each_node_mut(|node| {
        if let NodeMut::Scan(r::Scan::Recursive(scan)) = node {
            scan.recursive_term.output_column_list.swap(0, 1);
        }
    });
    assert!(!validate(&statement).is_empty());
}
