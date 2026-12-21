use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::resolved::{BuiltinFunction, Function};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, resolved as r};

mod aggregate;
mod array;
mod datetime;
mod encryption;
mod geography;
mod numeric;
mod registry;
mod string;

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("i", Type::Int64),
                Column::new("f", Type::Float64),
                Column::new("n", Type::Numeric),
                Column::new("s", Type::String),
                Column::new("b", Type::Bytes),
                Column::new("flag", Type::Bool),
                Column::new("j", Type::Json),
            ],
        ))
        .with_table(SimpleTable::new(
            "temporal",
            vec![
                Column::new("d", Type::Date),
                Column::new("ts", Type::Timestamp),
                Column::new("dt", Type::Datetime),
                Column::new("tm", Type::Time),
            ],
        ))
}

fn analyzed(sql: &str) -> r::Statement {
    super::analyzed_against(&catalog(), sql)
}

/// The first call `sql` projects, aggregates or windows, as `name(argument types) -> type`.
fn call_shape(sql: &str) -> String {
    fn shape(function: &Function, args: &[r::Expr], ty: &Type) -> String {
        let args: Vec<String> = args.iter().map(|a| a.ty().to_string()).collect();
        format!("{function}({}) -> {ty}", args.join(", "))
    }

    fn find(expr: &r::Expr) -> Option<String> {
        match expr {
            r::Expr::FunctionCall {
                function, args, ty, ..
            } => Some(shape(function, args, ty)),
            r::Expr::AggregateFunctionCall(call) => {
                Some(shape(&call.function, &call.args, &call.ty))
            }
            r::Expr::AnalyticFunctionCall(call) => {
                Some(shape(&call.function, &call.args, &call.ty))
            }
            _ => None,
        }
    }
    let stmt = analyzed(sql);
    let r::Statement::Query(query) = &stmt else {
        panic!("`{sql}` is not a query");
    };
    query
        .query
        .descendants()
        .filter_map(Node::as_scan)
        .find_map(|scan| match scan {
            r::Scan::Project(project) => project.exprs.iter().find_map(|c| find(&c.expr)),
            r::Scan::Aggregate(aggregate) => aggregate
                .base
                .aggregate_list
                .iter()
                .chain(&aggregate.base.group_by_list)
                .find_map(|c| find(&c.expr)),
            r::Scan::Analytic(analytic) => analytic
                .function_group_list
                .iter()
                .flat_map(|group| &group.analytic_function_list)
                .find_map(|c| find(&c.expr)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no function call in `{sql}`"))
}

#[track_caller]
fn assert_call_shapes(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(call_shape(sql), *want, "for `{sql}`");
    }
}

fn output_types(sql: &str) -> Vec<String> {
    let r::Statement::Query(query) = analyzed(sql) else {
        panic!("`{sql}` is not a query");
    };
    query
        .output_columns
        .iter()
        .map(|column| column.column.ty.to_string())
        .collect()
}

/// The arguments and concrete signature of the first call to `builtin` in `statement`.
fn builtin_call(
    statement: &r::Statement,
    builtin: BuiltinFunction,
) -> (&[r::Expr], Vec<r::SignatureArgument>) {
    Node::Statement(statement)
        .descendants()
        .find_map(|node| match node.as_expr()? {
            r::Expr::FunctionCall {
                function: Function::Builtin(function),
                args,
                signature,
                ..
            } if *function == builtin => Some((args.as_slice(), signature.arguments(args))),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no call to {builtin:?}"))
}

/// The values of `args`, each of which must be an untyped literal.
fn literal_values(args: &[r::Expr]) -> Vec<r::Value> {
    args.iter()
        .map(|arg| match arg {
            r::Expr::Literal {
                value,
                has_explicit_type: false,
                ..
            } => value.clone(),
            other => panic!("not an untyped literal: {other:?}"),
        })
        .collect()
}

/// Each case file here shows a statement's first call, as [`call_shape`] renders it, above its
/// tree.
#[test]
fn case_files_have_their_recorded_outcomes() {
    crate::cases::assert_case_files("tests/analyze/builtin_signatures", |_| {
        let catalog = catalog();
        move |sql: &str| {
            let tree = crate::analysis::tree(&catalog, sql)?;
            Ok(format!("{}\n{tree}", call_shape(sql)))
        }
    });
}
