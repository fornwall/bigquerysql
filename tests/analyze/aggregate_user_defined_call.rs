use crate::schema::table;
use crate::stub_function::function;
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::{PropertyGraph, SimpleFunction, WindowOrdering, WindowSupport};
use bigquerysql::resolved::FunctionKind;

const WINDOW: Option<WindowSupport> = Some(WindowSupport {
    partitioning: true,
    ordering: WindowOrdering::Optional,
    framing: true,
    null_handling: false,
});

fn aggregate(declaration: &str) -> SimpleFunction {
    SimpleFunction {
        kind: FunctionKind::Aggregate,
        ..function(declaration)
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    let mut with_a_constant = aggregate("h(x INT64, y INT64) INT64");
    with_a_constant.signature.arguments[1].is_not_aggregate = true;
    let js = |function| SimpleFunction {
        group: Some("js"),
        ..function
    };
    let mut catalog = SimpleCatalog::new()
        .with_table(table("t", "x INT64"))
        .with_property_graph(PropertyGraph::new(["graph"]));
    for function in [
        aggregate("f(x INT64) INT64"),
        function("scalar(x INT64) INT64"),
        with_a_constant,
        SimpleFunction {
            window: WINDOW,
            ..aggregate("g(x INT64, y INT64) INT64")
        },
        SimpleFunction {
            kind: FunctionKind::Analytic,
            window: WINDOW,
            ..function("nullary_analytic() INT64")
        },
        js(aggregate("js(x INT64) INT64")),
        js(aggregate("text(x STRING) INT64")),
        aggregate("sql_text(x STRING) INT64"),
        function("sql_scalar(x STRING) INT64"),
    ] {
        catalog = catalog.with_function(function);
    }
    catalog
}
