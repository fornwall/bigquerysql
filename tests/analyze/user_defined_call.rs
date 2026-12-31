use super::analyzed_against;
use crate::schema::table;
use crate::stub_function::function;
use bigquerysql::catalog::{ResolvedFunctionBody, SimpleFunction};
use bigquerysql::resolved::visit::{Node, Visitable as _};
use bigquerysql::resolved::{BuiltinFunction, Expr, Function};
use bigquerysql::{Catalog as _, SimpleCatalog};
use std::sync::Arc;

pub(crate) fn catalog() -> SimpleCatalog {
    let body = super::analyzed("CREATE FUNCTION f() AS ('constant')")
        .descendants()
        .find_map(|node| node.as_expr().cloned());
    let body = ResolvedFunctionBody {
        expr: body.expect("a body"),
        aggregate_expression_list: Vec::new(),
    };
    let mut catalog = SimpleCatalog::new()
        .with_table(table("t", "a INT64, b INT64, c INT64, s STRING"))
        .with_function(SimpleFunction {
            resolved_body: Some(body),
            ..function("ds.sql(s STRING, d DATE) STRING")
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
        "MiXeD(x INT64, y INT64) BOOL",
    ] {
        catalog = catalog.with_function(function(declaration));
    }
    for declaration in [
        "ds.other_language(x STRING) STRING",
        "sq_scratch.js_group(a STRING, b STRING) STRING",
    ] {
        catalog = catalog.with_function(SimpleFunction {
            group: Some("js"),
            ..function(declaration)
        });
    }
    catalog
}

#[test]
fn a_call_holds_the_function_that_the_catalog_returned() {
    let catalog = SimpleCatalog::new().with_function(function("ds.twice(x INT64) INT64"));
    let handle = catalog.find_function(&["ds", "twice"]).unwrap().unwrap();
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
