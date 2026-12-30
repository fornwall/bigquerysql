//! The bodies of views and functions that name what only a session has.

use crate::schema::table;
use crate::stub_function::function;
use bigquerysql::catalog::{SimpleFunction, SimpleTable};
use bigquerysql::resolved::FunctionKind;
use bigquerysql::{AnalyzeOptions, SimpleCatalog, analyze_with};

#[test]
fn a_temporary_function_calls_another() {
    let options = AnalyzeOptions {
        in_script_or_session: true,
        ..AnalyzeOptions::default()
    };
    for sql in [
        "CREATE TEMP FUNCTION g() AS (f() + (SELECT MAX(x) FROM temp1))",
        "CREATE TEMP FUNCTION g(x ANY TYPE) AS (x + f() + (SELECT MAX(x) FROM temp1))",
    ] {
        analyze_with(sql, &catalog(), &options).unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    let temporary = |name: &str| SimpleTable {
        is_temporary: true,
        ..table(name, "x INT64")
    };
    let function = |declaration: &str| SimpleFunction {
        is_temporary: true,
        ..function(declaration)
    };
    SimpleCatalog::new()
        .with_table(table("t", "x INT64"))
        .with_table(temporary("temp1"))
        .with_table(temporary("temp2"))
        .with_function(function("f() INT64"))
        .with_function(function("G() INT64"))
        .with_function(SimpleFunction {
            kind: FunctionKind::Aggregate,
            ..function("total(x INT64) INT64")
        })
}
