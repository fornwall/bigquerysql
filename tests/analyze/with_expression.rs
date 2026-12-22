use super::{analyzed, resolved};
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::types::Collation;

#[test]
fn with_bindings_preserve_scalar_and_nested_expression_collations() {
    for (sql, expected) in [
        (
            "SELECT WITH(a AS COLLATE('foo', 'und:ci'), b AS CONCAT(a, 'bar'), b)",
            Collation::UndCi,
        ),
        (
            "SELECT WITH(s AS STRUCT(COLLATE('foo', 'und:ci') AS value), s)",
            Collation::Children(vec![Collation::UndCi].into()),
        ),
        (
            "SELECT WITH(a AS [COLLATE('foo', 'und:ci')], a)",
            Collation::Children(vec![Collation::UndCi].into()),
        ),
    ] {
        let statement = analyzed(sql);
        let mut found = false;
        for node in statement.descendants() {
            let Node::Expr(r::Expr::WithExpr(with_expr)) = node else {
                continue;
            };
            found = true;
            for assignment in &with_expr.assignment_list {
                assert_eq!(assignment.column.collation, expected, "{sql}");
                assert_eq!(
                    assignment.column.collation,
                    assignment.expr.value_collation(),
                    "{sql}",
                );
            }
            assert_eq!(with_expr.expr.value_collation(), expected, "{sql}");
        }
        assert!(found, "{sql}");
    }
}

#[test]
fn a_variable_shadows_a_column_and_a_range_variable_of_the_same_name() {
    let shadowed_column =
        resolved("SELECT WITH(Value AS 2, Key + Value + LENGTH(KeyValue.Value)) FROM KeyValue");
    assert!(
        shadowed_column.contains("ColumnRef($with_expr.Value#3 INT64)"),
        "{shadowed_column}",
    );
    assert!(
        shadowed_column.contains("FunctionCall(length, args=[ColumnRef(KeyValue.Value#2 STRING)]"),
        "a table-qualified path still reaches the column:\n{shadowed_column}",
    );
}
