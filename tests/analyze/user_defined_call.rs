use super::analyzed_against;
use crate::schema::table;
use crate::stub_function::{StubFunction, function};
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::{FunctionNameInErrors, UserDefinedFunction};
use bigquerysql::resolved::visit::{Node, Visitable as _};
use bigquerysql::resolved::{BuiltinFunction, Expr, Function};
use std::sync::{Arc, OnceLock};

pub(crate) fn catalog() -> SimpleCatalog {
    let body = super::analyzed("CREATE FUNCTION f() AS ('constant')")
        .descendants()
        .find_map(|node| node.as_expr().cloned());
    let body = OnceLock::from((body.expect("a body"), Vec::new()));
    let mut catalog = SimpleCatalog::new()
        .with_table(table("t", "a INT64, b INT64, c INT64, s STRING"))
        .with_function(StubFunction {
            body: body.clone(),
            sql_parameter_name: Some("body_name"),
            ..function("ds.sql(signature_name STRING) STRING")
        })
        .with_function(StubFunction {
            body,
            ..function("ds.sql_without_names(x STRING) STRING")
        });
    for declaration in [
        "project.ds.twice(x INT64) INT64",
        // BigQuery refuses to create a function named like a builtin, so a builtin always wins.
        "ABS(x INT64) INT64",
        "NET.IP_FROM_STRING(x INT64) INT64",
        "ds.two_fields(x STRUCT<f0 INT64, f1 INT64>) INT64",
        "ds.three_fields(x STRUCT<f0 INT64, f1 INT64, f2 INT64>) INT64",
        "ds.as_date(x DATE) DATE",
        "ds.as_numeric(x NUMERIC) NUMERIC",
        "ds.pair(x INT64, y INT64) INT64",
        "ds.other_language(x STRING) STRING",
        "MiXeD(x INT64, y INT64) BOOL",
    ] {
        catalog = catalog.with_function(function(declaration));
    }
    for (declaration, upper_case, group_in_every_error) in [
        ("As_Is(x INT64, y INT64) BOOL", false, false),
        ("Grouped(x INT64, y INT64) BOOL", false, true),
        ("Shouted(x INT64, y INT64) BOOL", true, false),
        ("Upper_Grouped(x INT64, y INT64) BOOL", true, true),
    ] {
        catalog = catalog.with_function(StubFunction {
            name_in_errors: Some(FunctionNameInErrors {
                group: "Group",
                upper_case,
                group_in_every_error,
            }),
            ..function(declaration)
        });
    }
    catalog
}

#[test]
fn a_call_holds_the_function_that_the_catalog_returned() {
    let handle: Arc<dyn UserDefinedFunction> = Arc::new(function("ds.twice(x INT64) INT64"));
    let catalog = SimpleCatalog::new().with_shared_function(Arc::clone(&handle));
    let statement = analyzed_against(&catalog, "SELECT ds.twice(21)");
    let called = statement.descendants().find_map(|node| match node {
        Node::Expr(Expr::FunctionCall { function, .. }) => Some(function.clone()),
        _ => None,
    });
    let lookalike = Arc::new(function("ds.twice(x INT64) INT64"));
    assert_eq!(called, Some(Function::UserDefined(handle)));
    assert_ne!(called, Some(Function::UserDefined(lookalike)));
    let abs = BuiltinFunction::lookup(&["abs"]).unwrap();
    assert_ne!(called, Some(Function::Builtin(abs)));
}
