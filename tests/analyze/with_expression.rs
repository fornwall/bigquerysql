use super::resolved;

#[test]
fn with_bindings_preserve_scalar_and_nested_expression_collations() {
    use bigquerysql::resolved as r;
    use bigquerysql::resolved::visit::{Node, Visitable};
    use bigquerysql::{SimpleCatalog, analyze, types::Collation};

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
        let statement = analyze(sql, &SimpleCatalog::new())
            .expect(sql)
            .into_statement();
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
        assert!(r::validate::validate(&statement).is_empty(), "{sql}");
    }
}

#[test]
fn a_later_variable_reads_an_earlier_one_and_a_forward_reference_is_not_a_name() {
    let chained = resolved("SELECT WITH(a AS 1, b AS a + 2, b)");
    assert!(
        chained.contains("b#2 := $add(ColumnRef($with_expr.a#1) [INT64], Literal(Int64(2))"),
        "a variable resolving against the ones written before it moved:\n{chained}",
    );
}

#[test]
fn a_variable_shadows_a_column_a_select_alias_and_a_range_variable_of_the_same_name() {
    let shadowed_column =
        resolved("SELECT WITH(Value AS 2, Key + Value + LENGTH(KeyValue.Value)) FROM KeyValue");
    assert!(
        shadowed_column.contains("ColumnRef($with_expr.Value#3) [INT64]"),
        "the unqualified name reaching the variable rather than the table column moved:\n\
         {shadowed_column}",
    );
    assert!(
        shadowed_column.contains("length(ColumnRef(KeyValue.Value#2) [STRING])"),
        "the table-qualified path still reaching the column moved:\n{shadowed_column}",
    );

    let shadowed_range_variable = resolved("SELECT WITH(KeyValue AS 1, KeyValue) FROM KeyValue");
    assert!(
        shadowed_range_variable.contains("ColumnRef($with_expr.KeyValue#3) [INT64]"),
        "a variable named after the range variable no longer shadows it:\n\
         {shadowed_range_variable}",
    );
}

#[test]
fn a_variable_inside_an_aggregate_or_analytic_argument_is_refused_in_bigquerys_words() {
    let inner = resolved("SELECT SUM(WITH(a AS Key, a)) FROM KeyValue");
    assert!(
        inner.contains("WithExpr(a#3 := ColumnRef(KeyValue.Key#1)"),
        "a WITH expression written *inside* the aggregate argument introduces its own variable \
         and is not what that refusal is about:\n{inner}",
    );
}

#[test]
fn a_nested_with_expression_shadows_the_outer_variable_of_the_same_name() {
    let nested = resolved(
        "SELECT WITH(a AS 'abc', b AS WITH(a AS 'def', b AS 'ghi', CONCAT(a, b)), CONCAT(a, b))",
    );
    assert!(
        nested.contains(
            "concat(ColumnRef($with_expr.a#2) [STRING], ColumnRef($with_expr.b#3) [STRING])"
        ),
        "the inner expression reading the inner variables moved:\n{nested}",
    );
    assert!(
        nested.contains(
            "concat(ColumnRef($with_expr.a#1) [STRING], ColumnRef($with_expr.b#4) [STRING])"
        ),
        "the outer expression reading the outer variables moved:\n{nested}",
    );
}
