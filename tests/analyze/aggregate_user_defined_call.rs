use crate::schema::table;
use crate::stub_function::{StubFunction, function};
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::{PropertyGraph, WindowOrdering, WindowSupport};
use bigquerysql::resolved::FunctionKind;

const WINDOW: Option<WindowSupport> = Some(WindowSupport {
    partitioning: true,
    ordering: WindowOrdering::Optional,
    framing: true,
    null_handling: false,
});

fn aggregate(declaration: &str) -> StubFunction {
    StubFunction {
        kind: FunctionKind::Aggregate,
        ..function(declaration)
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    let mut with_a_constant = aggregate("h(x INT64, y INT64) INT64");
    with_a_constant.signature.arguments[1].is_not_aggregate = true;
    let sql = |function| StubFunction {
        is_sql: true,
        ..function
    };
    let mut catalog = SimpleCatalog::new()
        .with_table(table("t", "x INT64"))
        .with_property_graph(PropertyGraph::new(["graph"]));
    for function in [
        aggregate("f(x INT64) INT64"),
        function("scalar(x INT64) INT64"),
        with_a_constant,
        StubFunction {
            window: WINDOW,
            ..aggregate("g(x INT64, y INT64) INT64")
        },
        StubFunction {
            kind: FunctionKind::Analytic,
            window: WINDOW,
            ..function("nullary_analytic() INT64")
        },
        aggregate("text(x STRING) INT64"),
        sql(aggregate("sql_text(x STRING) INT64")),
        sql(function("sql_scalar(x STRING) INT64")),
    ] {
        catalog = catalog.with_function(function);
    }
    catalog
}
