use super::{ViolationKind, validate, walked_nodes};
use crate::catalog::{SimpleCatalog, SimplePropertyGraph};
use crate::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};
use crate::resolved::{ArrayAggregate, Expr, Statement};
use crate::types::{Collation, Type};

fn statement() -> Statement {
    let catalog = SimpleCatalog::new().with_property_graph(SimplePropertyGraph::new(["g"]));
    let statement = crate::analyze(
        "GRAPH g LET x=[1,2,3] LET z=ARRAY_AGG(x+1 ORDER BY x*2, x+3 LIMIT 2) RETURN z",
        &catalog,
    )
    .expect("horizontal aggregate resolves")
    .into_statement();
    assert_eq!(validate(&statement), Vec::new());
    statement
}

fn perturbed(change: impl FnOnce(&mut ArrayAggregate)) -> Statement {
    let mut statement = statement();
    let mut change = Some(change);
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(Expr::ArrayAggregate(array)) = node
            && let Some(change) = change.take()
        {
            change(array);
        }
    });
    assert!(change.is_none());
    statement
}

fn has_violation(statement: &Statement, expected: ViolationKind) {
    let violations = validate(statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == expected),
        "expected {expected:?}, found {violations:?}"
    );
}

#[test]
fn array_aggregate_validation_visits_each_input_and_modifier_once() {
    let statement = statement();
    let mut expected: Vec<_> = statement
        .descendants()
        .map(|node| (node.kind(), node.address()))
        .collect();
    let mut actual = walked_nodes(&statement);
    expected.sort_unstable();
    actual.sort_unstable();
    assert_eq!(actual, expected);
}

#[test]
fn array_aggregate_requires_an_array_with_the_declared_element_type_and_collation() {
    let scalar = perturbed(|array| array.array = Expr::int64_literal(1));
    has_violation(&scalar, ViolationKind::InconsistentColumnType);
    let wrong_element = perturbed(|array| array.element_column.ty = Type::String);
    has_violation(&wrong_element, ViolationKind::InconsistentColumnType);
    let wrong_collation = perturbed(|array| array.element_column.collation = Collation::UndCi);
    has_violation(&wrong_collation, ViolationKind::InconsistentColumnType);
}

#[test]
fn array_aggregate_requires_an_aggregate_function_in_its_aggregate_field() {
    let scalar = perturbed(|array| array.aggregate = Expr::int64_literal(1));
    has_violation(&scalar, ViolationKind::MisplacedAggregate);
}

#[test]
fn array_input_cannot_read_the_local_element_column() {
    let recursive = perturbed(|array| {
        array.array = Expr::local_column_ref(array.element_column.clone());
    });
    has_violation(&recursive, ViolationKind::ColumnNotVisible);
}

#[test]
fn array_precomputations_see_the_element_but_not_other_precomputations() {
    let recursive = perturbed(|array| {
        assert_eq!(array.pre_aggregate_computed_column_list.len(), 2);
        let sibling = array.pre_aggregate_computed_column_list[1].column.clone();
        array.pre_aggregate_computed_column_list[0].expr = Expr::local_column_ref(sibling);
    });
    has_violation(&recursive, ViolationKind::ColumnNotVisible);
}

#[test]
fn array_element_columns_are_not_visible_outside_the_array_aggregate() {
    let mut statement = statement();
    let element = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(Expr::ArrayAggregate(array)) => Some(array.element_column.clone()),
            _ => None,
        })
        .expect("array aggregate");
    let mut changed = false;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(expr) = node
            && matches!(expr, Expr::ColumnRef { column, .. } if column.name.as_ref() == "z")
        {
            **expr = Expr::local_column_ref(element.clone());
            changed = true;
        }
    });
    assert!(changed);
    has_violation(&statement, ViolationKind::ColumnNotVisible);
}

#[test]
fn array_aggregate_refuses_row_filtering_and_multilevel_aggregate_fields() {
    let filtered = perturbed(|array| {
        let Expr::AggregateFunctionCall(call) = &mut array.aggregate else {
            panic!("aggregate call")
        };
        call.where_expr = Some(Box::new(Expr::Literal {
            value: crate::resolved::Value::Bool(true),
            ty: Type::Bool,
            has_explicit_type: false,
            float_literal_id: Default::default(),
        }));
    });
    has_violation(&filtered, ViolationKind::ContradictoryStatementModifiers);
    let multilevel = perturbed(|array| {
        let Expr::AggregateFunctionCall(call) = &mut array.aggregate else {
            panic!("aggregate call")
        };
        call.multi_level = Some(Box::new(crate::resolved::AggregateGrouping {
            group_by_list: vec![crate::resolved::ComputedColumn {
                column: crate::resolved::ResolvedColumn::new(
                    1000,
                    "$group_by_list",
                    "g",
                    Type::Int64,
                ),
                expr: Expr::int64_literal(1),
            }],
            hint_list: Vec::new(),
            aggregate_list: Vec::new(),
            having_expr: None,
        }));
    });
    has_violation(&multilevel, ViolationKind::ContradictoryStatementModifiers);
}
