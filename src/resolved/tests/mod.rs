use super::visit::{Node, NodeMut, Visitable, VisitableMut};
use super::*;
use crate::catalog::{
    Column, Model, PropertyGraph, SimpleTable, SimpleTableValuedFunction,
    TableValuedFunctionArgument, TableValuedFunctionArgumentKind, TableValuedFunctionSignature,
};
use crate::types::StructField;

mod deep_chains;
mod nodes;
mod statements;
mod validate;
mod walk;

fn int64(value: i64) -> Expr {
    Expr::literal(Value::Int64(value), Type::Int64)
}

fn struct_of(name: &str, ty: Type) -> Type {
    Type::Struct(Arc::new(vec![StructField::named(name, ty)]))
}

/// A graph of `Person` nodes and, if it `is_connected`, `Knows` edges between them.
fn property_graph(graph: &str, is_connected: bool) -> PropertyGraph {
    let table = |name| SimpleTable::new(name, vec![Column::new("id", Type::Int64)]);
    let tables = crate::SimpleCatalog::new()
        .with_table(table("person"))
        .with_table(table("knows"));
    let mut sql = format!(
        "CREATE PROPERTY GRAPH {graph} NODE TABLES (person KEY(id) LABEL Person PROPERTIES(id))"
    );
    if is_connected {
        sql += " EDGE TABLES (knows KEY(id) SOURCE KEY(id) REFERENCES person(id) \
                DESTINATION KEY(id) REFERENCES person(id) LABEL Knows PROPERTIES(id))";
    }
    PropertyGraph::parse(&sql, &tables).expect("a valid graph")
}

fn catalog() -> crate::SimpleCatalog {
    let table = |name: &str, columns: Vec<(&str, Type)>| {
        let columns = columns.into_iter();
        SimpleTable::new(
            name,
            columns.map(|(name, ty)| Column::new(name, ty)).collect(),
        )
    };
    let table_function = |name: &str, arguments, column: &str| {
        let columns = vec![Column::new(column, Type::Int64)];
        let result = Some(columns);
        SimpleTableValuedFunction::new([name], TableValuedFunctionSignature { arguments, result })
    };
    crate::SimpleCatalog::new()
        .with_table(SimpleTable {
            primary_key: vec![0],
            ..table("t", vec![("x", Type::Int64), ("label", Type::String)])
        })
        .with_table(table("u", vec![("k", Type::Int64)]))
        .with_table(table(
            "structured",
            vec![("s", struct_of("a", Type::Int64))],
        ))
        .with_table(table(
            "series",
            vec![("ts", Type::Timestamp), ("v", Type::Int64)],
        ))
        .with_table_valued_function(table_function("one_row", vec![], "v"))
        .with_table_valued_function(table_function(
            "emit",
            vec![TableValuedFunctionArgument::scalar("n", Type::Int64)],
            "value",
        ))
        .with_table_valued_function(table_function(
            "pass",
            vec![TableValuedFunctionArgument::new(
                TableValuedFunctionArgumentKind::AnyRelation,
            )],
            "x",
        ))
        .with_property_graph(property_graph("g", true))
        .with_property_graph(property_graph("people", false))
        .with_model(Model {
            full_name: "m".to_owned(),
            ..Model::default()
        })
        .with_connection("us.conn")
}

fn analyzed(sql: &str) -> Statement {
    let parameters = crate::QueryParameters::named([("p", Type::Int64)]);
    let mut options = crate::AnalyzeOptions {
        query_parameters: parameters,
        ..crate::AnalyzeOptions::default()
    };
    options
        .variables
        .declare(crate::Variable::new("c", Type::Int64));
    let statement = crate::analyze_with(sql, &catalog(), &options)
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .into_statement();
    assert_eq!(super::validate::validate(&statement), [""; 0], "{sql}");
    statement
}

/// Changes the first node the pattern matches in the tree of a statement.
macro_rules! changed {
    ($sql:expr, $node:pat $(if $guard:expr)? => $change:expr $(,)?) => {{
        let mut statement = $crate::resolved::tests::analyzed($sql);
        let mut is_changed = false;
        statement.for_each_node_mut(|node| match node {
            $node if !is_changed $(&& $guard)? => {
                $change;
                is_changed = true;
            }
            _ => {}
        });
        assert!(is_changed, "{}: no node to change", $sql);
        statement
    }};
}
use changed;
