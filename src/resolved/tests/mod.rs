use super::visit::{Node, NodeMut, Visitable, VisitableMut};
use super::*;
use crate::catalog::{
    self, Column, GraphEdgeTable, GraphNodeTable, SimpleConstant, SimplePropertyGraph, SimpleTable,
    SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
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

/// A model or connection.
#[derive(Debug)]
struct NamedObject([String; 1]);

impl catalog::Model for NamedObject {
    fn name_path(&self) -> &[String] {
        &self.0
    }
}

impl catalog::Connection for NamedObject {
    fn name_path(&self) -> &[String] {
        &self.0
    }
}

/// A graph of `Person` nodes and, if it `is_connected`, `Knows` edges between them, both with
/// an `id`.
fn property_graph(graph: &str, is_connected: bool) -> SimplePropertyGraph {
    let id = Arc::new(catalog::GraphPropertyDeclaration::new("id", Type::Int64));
    let label = |name| Arc::new(catalog::GraphElementLabel::new(name, vec![Arc::clone(&id)]));
    let (person, knows) = (label("Person"), label("Knows"));
    let element = |name: &str, label: &Arc<catalog::GraphElementLabel>| {
        let table = SimpleTable::new(name, vec![Column::new("id", Type::Int64)]);
        let id = catalog::GraphPropertyDefinition::from_input_column(Arc::clone(&id), 0);
        let labels = vec![Arc::clone(label)];
        catalog::GraphElementTable::new(name, [graph], Arc::new(table), vec![0], labels, vec![id])
    };
    let node = Arc::new(GraphNodeTable::new(element("person", &person)));
    let end = || catalog::GraphNodeTableReference::new(Arc::clone(&node), vec![0], vec![0]);
    let edge = || Arc::new(GraphEdgeTable::new(element("knows", &knows), end(), end()));
    let edges = is_connected.then(edge).into_iter().collect();
    let labels = vec![person, Arc::clone(&knows)];
    SimplePropertyGraph::with_schema([graph], vec![id], labels, vec![node.clone()], edges)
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
        let result = TableValuedFunctionResult::RelationWithSchema(columns.clone());
        SimpleTableValuedFunction::new(
            [name],
            TableValuedFunctionSignature { arguments, result },
            TableValuedFunctionOutput::Fixed(columns),
        )
    };
    crate::SimpleCatalog::new()
        .with_table(
            table("t", vec![("x", Type::Int64), ("label", Type::String)]).with_primary_key(vec![0]),
        )
        .with_table(table("u", vec![("k", Type::Int64)]))
        .with_table(table(
            "structured",
            vec![("s", struct_of("a", Type::Int64))],
        ))
        .with_table(table(
            "series",
            vec![("ts", Type::Timestamp), ("v", Type::Int64)],
        ))
        .with_constant(SimpleConstant::new(["c"], Type::Int64, Value::Int64(1)))
        .with_table_valued_function(table_function("one_row", vec![], "v"))
        .with_table_valued_function(table_function(
            "emit",
            vec![TableValuedFunctionArgument::scalar("n", Type::Int64)],
            "value",
        ))
        .with_table_valued_function(table_function(
            "pass",
            vec![TableValuedFunctionArgument::any_relation()],
            "x",
        ))
        .with_property_graph(property_graph("g", true))
        .with_property_graph(property_graph("people", false))
        .with_model(NamedObject(["m".to_owned()]))
        .with_connection(NamedObject(["conn".to_owned()]))
}

fn analyzed(sql: &str) -> Statement {
    let parameters = crate::QueryParameters::named([("p", Type::Int64)]);
    let options = crate::AnalyzeOptions::default().with_query_parameters(parameters);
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
