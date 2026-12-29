use super::{analyzed_against, assert_well_formed};
use crate::schema::table;
use crate::stub_function::{StubFunction, function};
use bigquerysql::resolved::visit::Visitable as _;
use bigquerysql::resolved::{FunctionKind, Statement};
use bigquerysql::{
    AnalyzeOptions, Catalog as _, Error, SimpleCatalog, analyze_parsed, parse_script_statements,
};

/// Analyzes the last statement of `script`, which can call the functions that the others
/// create.
pub(crate) fn tree(script: &str) -> Result<String, Error> {
    let statements = parse_script_statements(script).collect::<Result<Vec<_>, _>>()?;
    let [creations @ .., call] = &statements[..] else {
        panic!("no statement")
    };
    let mut catalog = SimpleCatalog::new().with_table(table("t", "x INT64"));
    let options = AnalyzeOptions::default();
    for creation in creations {
        let analysis = analyze_parsed(creation, script, &catalog, &options).expect("is accepted");
        let Statement::CreateFunction(create) = analysis.into_statement() else {
            panic!("only the last statement calls")
        };
        let mut created = function("f() INT64");
        created.name_path = create.name_path;
        if create.is_aggregate {
            created.kind = FunctionKind::Aggregate;
        }
        created.signature = create.signature;
        if let Some(body) = create.function_expression {
            let result = &mut created.signature.result;
            *result = result.take().or_else(|| Some(body.ty().clone()));
            created.body = (body, create.aggregate_expression_list).into();
        }
        catalog = catalog.with_function(created);
    }
    let statement = analyze_parsed(call, script, &catalog, &options)?.into_statement();
    assert_well_formed(script, &statement);
    Ok(statement.debug_string())
}

#[test]
fn a_body_is_walked_once_however_often_it_is_called() {
    let mut script = "CREATE FUNCTION f0() AS (1); ".to_string();
    for level in 1..64 {
        let called = level - 1;
        script += &format!("CREATE FUNCTION f{level}() AS (f{called}() + f{called}()); ");
    }
    tree(&(script + "SELECT f63()")).unwrap();
}

#[test]
fn a_function_that_calls_itself_is_walked_once() {
    let catalog = SimpleCatalog::new().with_function(function("f() INT64"));
    let statement = analyzed_against(&catalog, "SELECT f()");
    let call = statement
        .descendants()
        .find_map(|node| node.as_expr().cloned());
    let cycle = catalog.find_function(&["f"]).unwrap();
    let body = &cycle.downcast_ref::<StubFunction>().unwrap().body;
    body.set((call.expect("a call"), Vec::new())).unwrap();
    analyzed_against(&catalog, "SELECT f()");
}
