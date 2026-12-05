use super::{analyzed, assert_resolves};
use bigquerysql::Type;
use bigquerysql::resolved::{
    self as r,
    validate::ViolationKind,
    visit::{Node, NodeMut, Visitable, VisitableMut},
};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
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
fn a_having_multi_level_aggregate_reads_select_aliases() {
    assert_resolves(
        &["SELECT x FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) GROUP BY x \
         HAVING SUM(y + x + AVG(x) GROUP BY y) > 10"],
    );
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
                kind: r::AggregateHavingModifierKind::Max,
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
fn body_traversal_visits_a_shared_dependency_once_per_pass() {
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
fn body_traversal_terminates_on_a_cycle() {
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
fn body_traversal_checks_nested_aggregate_definitions() {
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
fn body_traversal_reads_collations_through_called_functions() {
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
            "for `{sql}`"
        );
    }
}
