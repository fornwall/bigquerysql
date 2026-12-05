use super::analyzed;
use bigquerysql::Type;
use bigquerysql::resolved::{
    self as r,
    visit::{Node, NodeMut, Visitable, VisitableMut},
};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn multi_level_aggregate_arguments_see_only_grouped_outputs() {
    let mut statement = analyzed("SELECT SUM(SUM(x) GROUP BY MOD(x,2)) FROM UNNEST([1,2]) x");
    let input = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::AggregateFunctionCall(call)) if call.multi_level.is_some() => {
                let grouping = call.multi_level.as_ref().unwrap();
                let r::Expr::AggregateFunctionCall(inner) = &grouping.aggregate_list[0].expr else {
                    unreachable!()
                };
                Some(inner.args[0].clone())
            }
            _ => None,
        })
        .unwrap();
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && call.multi_level.is_some()
        {
            call.args[0] = input.clone();
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::ColumnNotVisible),
        "{violations:?}"
    );
}

#[test]
fn multi_level_aggregate_in_having_rewrites_select_aliases_to_local_group_outputs() {
    analyzed(
        "SELECT x FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) GROUP BY x HAVING SUM(y + x + AVG(x) GROUP BY y) > 10",
    );
}

#[test]
fn multi_level_aggregate_grouping_keys_cannot_read_nested_aggregate_outputs() {
    let mut statement = analyzed("SELECT SUM(SUM(x) GROUP BY MOD(x,2)) FROM UNNEST([1,2]) x");
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && let Some(grouping) = &mut call.multi_level
        {
            grouping.group_by_list[0].expr = r::Expr::ColumnRef {
                column: grouping.aggregate_list[0].column.clone(),
                is_correlated: false,
            };
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::ColumnNotVisible),
        "{violations:?}"
    );
}

#[test]
fn multi_level_aggregate_having_requires_boolean_grouped_expressions() {
    let sql =
        "CREATE VIEW v AS SELECT SUM(SUM(x) GROUP BY x HAVING SUM(x)>0) AS y FROM UNNEST([1,2]) x";
    for (ty, expected) in [
        (Type::Int64, r::validate::ViolationKind::TypeMismatch),
        (Type::Bool, r::validate::ViolationKind::ColumnNotVisible),
    ] {
        let mut statement = analyzed(sql);
        let mut changed = 0;
        statement.for_each_node_mut(|node| {
            if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
                && let Some(grouping) = &mut call.multi_level
            {
                grouping.having_expr = Some(Box::new(r::Expr::ColumnRef {
                    column: r::ResolvedColumn::new(1000, "missing", "predicate", ty.clone()),
                    is_correlated: false,
                }));
                changed += 1;
            }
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

#[test]
fn multi_level_aggregate_requires_grouping_keys_and_excludes_having_max_min() {
    for clear_keys in [true, false] {
        let mut statement = analyzed("SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x");
        let mut changed = 0;
        statement.for_each_node_mut(|node| {
            if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
                && let Some(grouping) = &mut call.multi_level
            {
                if clear_keys {
                    grouping.group_by_list.clear();
                } else {
                    call.having_modifier = Some(Box::new(r::AggregateHavingModifier {
                        kind: r::AggregateHavingModifierKind::Max,
                        expr: r::Expr::ColumnRef {
                            column: grouping.group_by_list[0].column.clone(),
                            is_correlated: false,
                        },
                    }));
                }
                changed += 1;
            }
        });
        assert_eq!(changed, 1);
        let violations = r::validate::validate(&statement);
        assert!(
            violations.iter().any(|violation| violation.kind
                == r::validate::ViolationKind::ContradictoryStatementModifiers),
            "{violations:?}"
        );
    }
}

#[test]
fn multi_level_aggregate_inner_computations_must_be_aggregate_calls() {
    let mut statement = analyzed("SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x");
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && let Some(grouping) = &mut call.multi_level
        {
            let nested = &mut grouping.aggregate_list[0];
            let r::Expr::AggregateFunctionCall(inner) = &nested.expr else {
                unreachable!()
            };
            nested.expr = inner.args[0].clone();
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::MisplacedAggregate),
        "{violations:?}"
    );
}

#[test]
fn multi_level_aggregate_hints_cannot_read_columns() {
    let mut statement = analyzed("SELECT SUM(SUM(x) GROUP @{abc=1} BY x) FROM UNNEST([1,2]) x");
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && let Some(grouping) = &mut call.multi_level
        {
            grouping.hint_list[0].value = grouping.group_by_list[0].expr.clone();
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::InvalidOption),
        "{violations:?}"
    );
}

#[test]
fn multi_level_aggregate_grouping_keys_cannot_contain_aggregate_calls() {
    let mut statement = analyzed("SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1,2]) x");
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(r::Expr::AggregateFunctionCall(call)) = node
            && let Some(grouping) = &mut call.multi_level
        {
            grouping.group_by_list[0].expr = grouping.aggregate_list[0].expr.clone();
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = r::validate::validate(&statement);
    assert!(
        violations
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::MisplacedAggregate),
        "{violations:?}"
    );
}

#[derive(Debug)]
struct BodyFunction {
    names: Vec<String>,
    kind: bigquerysql::resolved::FunctionKind,
    signature: [bigquerysql::catalog::UserDefinedFunctionSignature; 1],
    body: OnceLock<(r::Expr, Vec<r::ComputedColumn>)>,
    visits: AtomicUsize,
}

impl BodyFunction {
    fn new(name: &str) -> Arc<Self> {
        Self::of_kind(name, bigquerysql::resolved::FunctionKind::Scalar)
    }

    fn of_kind(name: &str, kind: bigquerysql::resolved::FunctionKind) -> Arc<Self> {
        Arc::new(Self {
            names: vec![name.to_owned()],
            kind,
            signature: [bigquerysql::catalog::UserDefinedFunctionSignature {
                arguments: Vec::new(),
                result_type: Type::Int64,
            }],
            body: OnceLock::new(),
            visits: AtomicUsize::new(0),
        })
    }
}

impl bigquerysql::catalog::UserDefinedFunction for BodyFunction {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn name_path(&self) -> &[String] {
        &self.names
    }
    fn kind(&self) -> bigquerysql::resolved::FunctionKind {
        self.kind
    }
    fn signatures(&self) -> &[bigquerysql::catalog::UserDefinedFunctionSignature] {
        &self.signature
    }
    fn resolved_body(&self) -> Option<bigquerysql::catalog::ResolvedFunctionBody<'_>> {
        self.visits.fetch_add(1, Ordering::Relaxed);
        let (expr, aggregate_expression_list) = self.body.get()?;
        Some(bigquerysql::catalog::ResolvedFunctionBody {
            expr,
            aggregate_expression_list,
        })
    }
}

fn body_call(function: Arc<BodyFunction>) -> r::Expr {
    let signature = analyzed("SELECT RAND()")
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::FunctionCall { signature, .. }) => Some(signature.clone()),
            _ => None,
        })
        .unwrap();
    r::Expr::FunctionCall {
        hint_list: Vec::new(),
        function: bigquerysql::resolved::Function::UserDefined(function),
        written_alias: r::WrittenAlias::Canonical,
        args: Vec::new(),
        ty: Type::Int64,
        error_mode: r::ErrorMode::DefaultErrorMode,
        signature,
        collation_list: Default::default(),
    }
}

#[test]
fn called_function_body_traversals_visit_shared_dependencies_once_per_pass() {
    let leaf = BodyFunction::new("leaf");
    let wrapper = BodyFunction::new("wrapper");
    wrapper
        .body
        .set((body_call(Arc::clone(&leaf)), Vec::new()))
        .unwrap();
    let mut catalog = bigquerysql::SimpleCatalog::new();
    catalog.add_function_handle(leaf.clone());
    catalog.add_function_handle(wrapper.clone());
    bigquerysql::analyze("SELECT wrapper()", &catalog).unwrap();
    let wrapper_visits = wrapper.visits.swap(0, Ordering::Relaxed);
    let leaf_visits = leaf.visits.swap(0, Ordering::Relaxed);
    assert!(wrapper_visits > 0);
    assert!(leaf_visits > 0);
    bigquerysql::analyze("SELECT wrapper(), leaf(), wrapper()", &catalog).unwrap();
    assert_eq!(wrapper.visits.load(Ordering::Relaxed), wrapper_visits);
    assert_eq!(leaf.visits.load(Ordering::Relaxed), leaf_visits);
}

#[test]
fn called_function_body_traversal_terminates_on_a_cycle() {
    let acyclic = BodyFunction::new("acyclic");
    let function = BodyFunction::new("cycle");
    function
        .body
        .set((body_call(Arc::clone(&function)), Vec::new()))
        .unwrap();
    let mut catalog = bigquerysql::SimpleCatalog::new();
    catalog.add_function_handle(acyclic.clone());
    catalog.add_function_handle(function.clone());
    bigquerysql::analyze("SELECT acyclic()", &catalog).unwrap();
    let acyclic_visits = acyclic.visits.load(Ordering::Relaxed);
    assert!(acyclic_visits > 0);
    bigquerysql::analyze("SELECT cycle()", &catalog).unwrap();
    assert_eq!(function.visits.load(Ordering::Relaxed), acyclic_visits);
}

#[test]
fn called_function_body_traversal_checks_nested_aggregate_definitions() {
    let definition = analyzed("CREATE AGGREGATE FUNCTION f(x INT64) AS (SUM(x GROUP BY x))");
    let r::Statement::CreateFunction(definition) = definition else {
        unreachable!()
    };
    let function = BodyFunction::new("leaf");
    function
        .body
        .set((
            definition.function_expression.unwrap(),
            definition.aggregate_expression_list,
        ))
        .unwrap();
    let wrapper = BodyFunction::new("wrapper");
    wrapper
        .body
        .set((body_call(Arc::clone(&function)), Vec::new()))
        .unwrap();
    let mut catalog = bigquerysql::SimpleCatalog::new();
    catalog.add_function_handle(wrapper);
    let error = bigquerysql::analyze("SELECT wrapper()", &catalog).unwrap_err();
    assert_eq!(
        error.analysis_kind(),
        Some(bigquerysql::AnalysisKind::ProductRestriction)
    );
    assert_eq!(
        error.message(),
        "Function sum has empty aggregate function list. This is not supported in multi-level aggregation."
    );
}

#[test]
fn called_function_body_traversal_reads_collations_through_scalar_and_aggregate_calls() {
    let definition =
        analyzed("CREATE FUNCTION g() AS (ARRAY_IS_DISTINCT([COLLATE('a', 'und:ci')]))");
    let r::Statement::CreateFunction(definition) = definition else {
        unreachable!()
    };
    let body = definition.function_expression.unwrap();
    let mut catalog = bigquerysql::SimpleCatalog::new();
    for (name, kind) in [
        ("scalar", bigquerysql::resolved::FunctionKind::Scalar),
        ("aggregate", bigquerysql::resolved::FunctionKind::Aggregate),
    ] {
        let function = BodyFunction::of_kind(name, kind);
        function.body.set((body.clone(), Vec::new())).unwrap();
        catalog.add_function_handle(function);
    }
    for sql in ["SELECT scalar()", "SELECT aggregate() FROM UNNEST([1])"] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.message(),
            "Collation is not supported by ARRAY_IS_DISTINCT function.",
            "`{sql}`: the collation rule reads the body of a called SQL function, aggregate \
             or not, as BigQuery does in script-dry-run-array-is-distinct.yml"
        );
    }
}
