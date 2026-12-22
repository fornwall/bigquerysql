use super::analyzed;
use bigquerysql::Type;
use bigquerysql::ast;
use bigquerysql::resolved::{
    self as r,
    validate::ViolationKind,
    visit::{Node, NodeMut, Visitable, VisitableMut},
};

/// Rewrites the one multi-level aggregate call `sql` resolves to and expects `expected` from the
/// validator.
#[track_caller]
fn assert_mutation_violates(
    sql: &str,
    expected: ViolationKind,
    mutate: impl Fn(&mut r::AggregateCall),
) {
    let mut statement = analyzed(sql);
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && call.multi_level.is_some()
        {
            mutate(call);
            changed += 1;
        }
    });
    assert_eq!(changed, 1, "for `{sql}`");
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == expected),
        "for `{sql}`: {violations:?}"
    );
}

fn grouping(call: &mut r::AggregateCall) -> &mut r::AggregateGrouping {
    call.multi_level
        .as_deref_mut()
        .expect("a multi-level aggregate")
}

#[test]
fn multi_level_aggregate_arguments_see_only_grouped_outputs() {
    let sql = "SELECT SUM(SUM(x) GROUP BY MOD(x,2)) FROM UNNEST([1,2]) x";
    let input = analyzed(sql)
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
    assert_mutation_violates(sql, ViolationKind::ColumnNotVisible, |call| {
        call.args[0] = input.clone();
    });
}

#[test]
fn multi_level_grouping_keys_cannot_read_aggregate_outputs() {
    assert_mutation_violates(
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
        assert_mutation_violates(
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
    assert_mutation_violates(
        SQL,
        ViolationKind::ContradictoryStatementModifiers,
        |call| {
            grouping(call).group_by_list.clear();
        },
    );
    assert_mutation_violates(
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
    assert_mutation_violates(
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
    assert_mutation_violates(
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
    assert_mutation_violates(
        "SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x",
        ViolationKind::MisplacedAggregate,
        |call| {
            let grouping = grouping(call);
            grouping.group_by_list[0].expr = grouping.aggregate_list[0].expr.clone();
        },
    );
}
