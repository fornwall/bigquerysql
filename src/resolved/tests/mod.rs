use super::visit::{Node, NodeMut, Visitable, VisitableMut};
use super::*;
use crate::catalog::{
    self, Column, Constant, PropertyGraph, SimpleTable, SimpleTableValuedFunction,
    TableValuedFunctionArgument, TableValuedFunctionArgumentKind, TableValuedFunctionResult,
    TableValuedFunctionSignature,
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

fn literal(value: Value, ty: Type) -> Expr {
    Expr::Literal {
        value,
        ty,
        has_explicit_type: false,
        float_literal_id: FloatLiteralId::default(),
    }
}

fn struct_of(name: &str, ty: Type) -> Type {
    Type::Struct(Arc::new(vec![StructField::named(name, ty)]))
}

/// A graph of `Person` nodes and, if it `is_connected`, `Knows` edges between them, both with
/// an `id`.
fn property_graph(graph: &str, is_connected: bool) -> PropertyGraph {
    let id = Arc::new(catalog::GraphPropertyDeclaration {
        name: "id".to_owned(),
        ty: Type::Int64,
        is_measure: false,
    });
    let label = |name: &str| {
        Arc::new(catalog::GraphElementLabel {
            name: name.to_owned(),
            property_declarations: vec![Arc::clone(&id)],
        })
    };
    let (person, knows) = (label("Person"), label("Knows"));
    let element = |name: &str, label| catalog::GraphElementTable {
        name: name.to_owned(),
        property_graph_name_path: vec![graph.to_owned()],
        input_table: Arc::new(SimpleTable::new(name, vec![Column::new("id", Type::Int64)])),
        key_columns: vec![0],
        labels: vec![Arc::clone(label)],
        property_definitions: vec![catalog::GraphPropertyDefinition {
            declaration: Arc::clone(&id),
            value: catalog::GraphPropertyValue::InputColumn(0),
        }],
    };
    let node_table = Arc::new(element("person", &person));
    let end = || catalog::GraphNodeTableReference {
        node_table: Arc::clone(&node_table),
        edge_columns: vec![0],
        node_columns: vec![0],
    };
    let edge = || {
        Arc::new(catalog::GraphEdgeTable {
            element: element("knows", &knows),
            source: end(),
            destination: end(),
        })
    };
    PropertyGraph {
        edge_tables: is_connected.then(edge).into_iter().collect(),
        node_tables: vec![Arc::clone(&node_table)],
        labels: vec![person, Arc::clone(&knows)],
        property_declarations: vec![Arc::clone(&id)],
        ..PropertyGraph::new([graph])
    }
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
        let result = TableValuedFunctionResult::RelationWithSchema(columns);
        SimpleTableValuedFunction::new([name], TableValuedFunctionSignature { arguments, result })
    };
    crate::SimpleCatalog::new()
        .with_table(crate::SimpleTable {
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
        .with_constant(Constant {
            name: "c".to_owned(),
            ty: Type::Int64,
            value: Some(Value::Int64(1)),
        })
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
        .with_model("m")
        .with_connection("conn")
}

fn analyzed(sql: &str) -> Statement {
    let parameters = crate::QueryParameters::named([("p", Type::Int64)]);
    let options = crate::AnalyzeOptions {
        query_parameters: parameters,
        ..crate::AnalyzeOptions::default()
    };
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
