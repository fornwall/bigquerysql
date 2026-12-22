use super::analyzed_against;
use crate::schema::table;
use crate::stub_function::{StubFunction, function};
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::{
    CatalogFunctionOptions, SimplePropertyGraph, WindowOrdering, WindowSupport,
};
use bigquerysql::resolved::validate::{ViolationKind, validate};
use bigquerysql::resolved::visit::{NodeMut, VisitableMut as _};
use bigquerysql::resolved::{Expr, Function, FunctionKind};
use std::sync::Arc;

const WINDOWED: CatalogFunctionOptions = CatalogFunctionOptions {
    window: Some(WindowSupport {
        ordering: WindowOrdering::Optional,
        framing: true,
        null_handling: true,
    }),
    order_by_and_limit: true,
};

fn aggregate(declaration: &str) -> StubFunction {
    StubFunction {
        kind: FunctionKind::Aggregate,
        ..function(declaration)
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    let mut with_a_constant = aggregate("h(x INT64, y INT64) INT64");
    with_a_constant.signature.arguments[1].is_not_aggregate = true;
    let sql = |function, sql_parameter_name| StubFunction {
        is_sql: true,
        sql_parameter_name,
        ..function
    };
    let mut catalog = SimpleCatalog::new()
        .with_table(table("t", "x INT64"))
        .with_property_graph(SimplePropertyGraph::new(["graph"]));
    for function in [
        aggregate("f(x INT64) INT64"),
        function("scalar(x INT64) INT64"),
        with_a_constant,
        StubFunction {
            options: Some(WINDOWED),
            ..aggregate("g(x INT64, y INT64) INT64")
        },
        StubFunction {
            kind: FunctionKind::Analytic,
            options: Some(WINDOWED),
            ..function("nullary_analytic() INT64")
        },
        aggregate("text(x STRING) INT64"),
        sql(aggregate("sql_text(x STRING) INT64"), Some("body_name")),
        sql(aggregate("sql_text_without_names(x STRING) INT64"), None),
        sql(function("sql_scalar(x STRING) INT64"), Some("body_name")),
    ] {
        catalog = catalog.with_function(function);
    }
    catalog
}

#[test]
fn a_resolved_analytic_call_on_a_routine_is_malformed() {
    let mut statement = analyzed_against(&catalog(), "SELECT g(x, x) OVER () AS r FROM t");
    let routine = Arc::new(aggregate("g(x INT64, y INT64) INT64"));
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(Expr::AnalyticFunctionCall(call)) = node {
            call.function = Function::UserDefined(routine.clone());
        }
    });
    let violations = validate(&statement);
    assert!(
        violations.iter().any(|violation| {
            violation.kind == ViolationKind::TypeMismatch
                && violation
                    .detail
                    .ends_with("has incompatible kind Aggregate")
        }),
        "{violations:?}"
    );
}
