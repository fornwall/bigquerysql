use crate::schema::table;
use bigquerysql::resolved::BuiltinFunction;
use bigquerysql::resolved::visit::Node;
use bigquerysql::{SimpleCatalog, analyze, resolved as r};

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(table(
            "t",
            "i INT64, f FLOAT64, n NUMERIC, s STRING, b BYTES, flag BOOL, j JSON",
        ))
        .with_table(table(
            "temporal",
            "d DATE, ts TIMESTAMP, dt DATETIME, tm TIME",
        ))
}

fn analyzed(sql: &str) -> r::Statement {
    super::analyzed_against(&catalog(), sql)
}

/// Each call in `statement`, as `name(argument types) -> type`. The type of an argument follows
/// the name of its parameter, if that has one.
fn calls(statement: &r::Statement) -> String {
    let mut lines = String::new();
    for node in Node::Statement(statement).descendants() {
        let (function, args, signature, ty) = match node.as_expr() {
            Some(r::Expr::FunctionCall {
                function,
                args,
                signature,
                ty,
                ..
            }) => (function, args, signature, ty),
            Some(r::Expr::AggregateFunctionCall(call)) => {
                (&call.function, &call.args, &call.signature, &call.ty)
            }
            Some(r::Expr::AnalyticFunctionCall(call)) => {
                (&call.function, &call.args, &call.signature, &call.ty)
            }
            _ => continue,
        };
        let parameters = signature.arguments(args);
        let names = parameters
            .iter()
            .flat_map(|parameter| std::iter::repeat_n(parameter.name(), parameter.occurrences));
        let args: Vec<_> = args
            .iter()
            .zip(names.chain(std::iter::repeat(None)))
            .map(|(arg, name)| match name {
                Some(name) => format!("{name} => {}", arg.ty()),
                None => arg.ty().to_string(),
            })
            .collect();
        lines += &format!("{function}({}) -> {ty}\n", args.join(", "));
    }
    lines
}

/// Each case file here shows the calls of a statement, as [`calls`] renders them, above its tree.
#[test]
fn case_files_have_their_recorded_outcomes() {
    crate::cases::assert_case_files("tests/analyze/builtin_signatures", |_| {
        let catalog = catalog();
        move |sql: &str| {
            let tree = crate::analysis::tree(&catalog, sql)?;
            Ok(calls(&analyzed(sql)) + &tree)
        }
    });
}

#[test]
fn no_registered_builtin_name_is_reported_as_not_found() {
    let not_found: Vec<String> = BuiltinFunction::ALL
        .iter()
        .filter(|builtin| !builtin.name().starts_with('$'))
        .map(|builtin| format!("SELECT {}()", builtin.name()))
        .filter_map(|sql| analyze(&sql, &catalog()).err())
        .map(|error| error.to_string())
        .filter(|rendered| rendered.starts_with("Function not found"))
        .collect();
    assert_eq!(not_found, Vec::<String>::new());
}
