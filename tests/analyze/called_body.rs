use super::assert_well_formed;
use crate::schema::table;
use bigquerysql::catalog::{ResolvedFunctionBody, SimpleFunction};
use bigquerysql::resolved::{FunctionKind, Statement};
use bigquerysql::{AnalyzeOptions, Error, SimpleCatalog, analyze_parsed, parse_statements};

/// Analyzes the last statement of `script`, which can call the functions that the others
/// create.
pub(crate) fn tree(script: &str) -> Result<String, Error> {
    let statements = parse_statements(script).collect::<Result<Vec<_>, _>>()?;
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
        let kind = if create.is_aggregate {
            FunctionKind::Aggregate
        } else {
            FunctionKind::Scalar
        };
        let mut created = SimpleFunction::new(create.name_path, kind, create.signature);
        if let Some(expr) = create.function_expression {
            let result = &mut created.signature.result;
            *result = result.take().or_else(|| Some(expr.ty().clone()));
            created.resolved_body = Some(ResolvedFunctionBody {
                expr,
                aggregate_expression_list: create.aggregate_expression_list,
            });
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
