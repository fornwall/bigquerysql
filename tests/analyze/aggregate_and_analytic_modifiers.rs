use super::analyzed;

#[test]
fn a_resolved_where_modifier_must_be_a_visible_bool() {
    use bigquerysql::Type;
    use bigquerysql::resolved::{
        self as r,
        visit::{NodeMut, VisitableMut},
    };

    for sql in [
        "SELECT SUM(Key) FROM KeyValue",
        "SELECT SUM(Key) OVER () FROM KeyValue",
    ] {
        for (ty, expected) in [
            (Type::Int64, r::validate::ViolationKind::TypeMismatch),
            (Type::Bool, r::validate::ViolationKind::ColumnNotVisible),
        ] {
            let mut statement = analyzed(sql);
            let mut changed = 0;
            statement.for_each_node_mut(|node| {
                let slot = match node {
                    NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) => &mut call.where_expr,
                    NodeMut::Expr(r::Expr::AnalyticFunctionCall(call)) => &mut call.where_expr,
                    _ => return,
                };
                *slot = Some(Box::new(r::Expr::ColumnRef {
                    column: r::ResolvedColumn::new(1000, "missing", "predicate", ty.clone()),
                    is_correlated: false,
                }));
                changed += 1;
            });
            assert_eq!(changed, 1);
            let violations = r::validate::validate(&statement);
            assert!(
                violations
                    .iter()
                    .any(|violation| violation.kind == expected),
                "{violations:?}"
            );
        }
    }
}
