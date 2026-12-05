use super::analyzed_against;

use bigquerysql::resolved::Value;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    Catalog, Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        CatalogError, Connection, Constant, GraphEdgeTable, GraphNodeTable,
        InstalledGraphElementLabel, InstalledGraphPropertyDeclaration, Model, PropertyGraph,
        SimpleConnection, SimpleConstant, SimpleModel, SimplePropertyGraph,
        SimpleTableValuedFunction, Table, TableValuedFunction, TableValuedFunctionArgument,
        TableValuedFunctionOutput, TableValuedFunctionResult, TableValuedFunctionSignature,
        UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunction,
        UserDefinedFunctionSignature,
    },
    resolved as r,
    resolved::{ArgumentCardinality, Function},
};
use std::any::Any;
use std::sync::Arc;

#[derive(Debug)]
struct HostTable {
    columns: Vec<Column>,
}

impl Table for HostTable {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name(&self) -> &str {
        "ledger"
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn primary_key(&self) -> Option<&[usize]> {
        None
    }

    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
        None
    }

    fn is_partitioned(&self) -> bool {
        false
    }
}

#[derive(Debug)]
struct HostConstant {
    name_path: Vec<String>,
    value: Value,
}

impl Constant for HostConstant {
    fn is_script_variable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn ty(&self) -> &Type {
        &Type::Int64
    }

    fn value(&self) -> Option<&Value> {
        Some(&self.value)
    }
}

#[derive(Debug)]
struct HostPropertyGraph {
    name_path: Vec<String>,
}

impl PropertyGraph for HostPropertyGraph {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn node_tables(&self) -> &[Arc<GraphNodeTable>] {
        &[]
    }

    fn edge_tables(&self) -> &[Arc<GraphEdgeTable>] {
        &[]
    }

    fn labels(&self) -> &[Arc<InstalledGraphElementLabel>] {
        &[]
    }

    fn property_declarations(&self) -> &[Arc<InstalledGraphPropertyDeclaration>] {
        &[]
    }

    fn label_not_found(&self, name: &str) -> String {
        format!("no label {name}")
    }
}

#[derive(Debug)]
struct HostModel {
    name_path: Vec<String>,
}

impl Model for HostModel {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }
}

#[derive(Debug)]
struct HostConnection {
    name_path: Vec<String>,
}

impl Connection for HostConnection {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }
}

#[derive(Debug)]
struct HostTableValuedFunction {
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
}

impl TableValuedFunction for HostTableValuedFunction {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn signatures(&self) -> &[TableValuedFunctionSignature] {
        &self.signatures
    }

    fn uses_upper_case_sql_name(&self) -> bool {
        false
    }

    fn body_instantiation_not_ported(&self) -> Option<String> {
        None
    }

    fn resolve(
        &self,
        matched_signature: &TableValuedFunctionSignature,
        _actual_arguments: &[r::ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String> {
        match &matched_signature.result {
            TableValuedFunctionResult::RelationWithSchema(columns) => Ok(columns.clone()),
            TableValuedFunctionResult::AnyRelation => unreachable!("the signature has a schema"),
        }
    }
}

#[derive(Debug)]
struct HostUserDefinedFunction {
    name_path: Vec<String>,
    signatures: Vec<UserDefinedFunctionSignature>,
}

impl UserDefinedFunction for HostUserDefinedFunction {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> bigquerysql::resolved::FunctionKind {
        bigquerysql::resolved::FunctionKind::Scalar
    }

    fn signatures(&self) -> &[UserDefinedFunctionSignature] {
        &self.signatures
    }
}

#[derive(Debug)]
struct HostCatalog {
    table: Arc<HostTable>,
    constant: Arc<HostConstant>,
    property_graph: Arc<HostPropertyGraph>,
    model: Arc<HostModel>,
    connection: Arc<HostConnection>,
    table_valued_function: Arc<HostTableValuedFunction>,
    user_defined_function: Arc<HostUserDefinedFunction>,
}

impl HostCatalog {
    fn new() -> Self {
        HostCatalog {
            table: Arc::new(HostTable {
                columns: vec![Column::new("entry", Type::Int64)],
            }),
            constant: Arc::new(HostConstant {
                name_path: vec!["ledger_epoch".to_owned()],
                value: Value::Int64(1978),
            }),
            property_graph: Arc::new(HostPropertyGraph {
                name_path: vec!["ledger_graph".to_owned()],
            }),
            model: Arc::new(HostModel {
                name_path: vec!["ledger_model".to_owned()],
            }),
            connection: Arc::new(HostConnection {
                name_path: vec!["ledger_connection".to_owned()],
            }),
            table_valued_function: Arc::new(HostTableValuedFunction {
                name_path: vec!["ledger_rows".to_owned()],
                signatures: vec![TableValuedFunctionSignature {
                    arguments: vec![
                        TableValuedFunctionArgument::any_model(),
                        TableValuedFunctionArgument::any_connection(),
                    ],
                    result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                        "out",
                        Type::Int64,
                    )]),
                }],
            }),
            user_defined_function: Arc::new(HostUserDefinedFunction {
                name_path: vec!["ledger_ns".to_owned(), "ledger_double".to_owned()],
                signatures: vec![UserDefinedFunctionSignature {
                    arguments: vec![UserDefinedArgumentInfo {
                        name: Some("x".to_owned()),
                        ty: UserDefinedArgumentType::Concrete(Type::Int64),
                        cardinality: ArgumentCardinality::Required,
                        is_not_aggregate: false,
                    }],
                    result_type: Type::Int64,
                }],
            }),
        }
    }
}

fn names(path: &[&str], registered: &str) -> bool {
    matches!(path.last(), Some(last) if last.eq_ignore_ascii_case(registered))
}

macro_rules! registered_under {
    ($($method:ident, $field:ident, $found:ty, $registered:literal;)*) => {
        $(
            fn $method(&self, path: &[&str]) -> Result<$found, CatalogError> {
                if names(path, $registered) {
                    Ok(Arc::clone(&self.$field) as $found)
                } else {
                    Err(CatalogError::NotFound)
                }
            }
        )*
    };
}

impl Catalog for HostCatalog {
    registered_under! {
        find_table, table, Arc<dyn Table>, "ledger";
        find_property_graph, property_graph, Arc<dyn PropertyGraph>, "ledger_graph";
        find_model, model, Arc<dyn Model>, "ledger_model";
        find_connection, connection, Arc<dyn Connection>, "ledger_connection";
        find_table_valued_function, table_valued_function, Arc<dyn TableValuedFunction>,
            "ledger_rows";
        find_function, user_defined_function, Arc<dyn UserDefinedFunction>, "ledger_double";
    }

    fn find_constant(&self, path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        match path.first() {
            Some(first) if first.eq_ignore_ascii_case("ledger_epoch") => {
                Ok((Arc::clone(&self.constant) as Arc<dyn Constant>, 1))
            }
            _ => Err(CatalogError::NotFound),
        }
    }
}

/// Asserts that `object`, reached through a resolved node's `Arc<dyn _>` as
/// `node.field.as_any()`, is the very allocation the host registered.
#[track_caller]
fn assert_registered<T: Any>(object: &dyn Any, registered: &Arc<T>) {
    let recovered = object
        .downcast_ref::<T>()
        .expect("the resolved tree holds the host's own object");
    assert!(std::ptr::eq(recovered, &**registered));
}

#[test]
fn a_table_scan_holds_the_hosts_table() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT entry FROM ledger");
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Table(scan)) => Some(scan),
            _ => None,
        })
        .expect("a table scan");
    assert_registered(scan.table.as_any(), &catalog.table);
}

#[test]
fn a_constant_reference_holds_the_hosts_constant() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT ledger_epoch");
    let constant = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::Constant { constant, .. }) => Some(constant),
            _ => None,
        })
        .expect("a constant reference");
    assert_registered(constant.as_any(), &catalog.constant);
}

#[test]
fn a_graph_table_scan_holds_the_hosts_property_graph() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(
        &catalog,
        "SELECT one FROM GRAPH_TABLE(ledger_graph MATCH (n) COLUMNS(1 AS one))",
    );
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::GraphTable(scan)) => Some(scan),
            _ => None,
        })
        .expect("a graph table scan");
    assert_registered(scan.property_graph.as_any(), &catalog.property_graph);
}

#[test]
fn a_tvf_scan_holds_the_hosts_function_model_and_connection() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(
        &catalog,
        "SELECT out FROM ledger_rows(MODEL ledger_model, CONNECTION ledger_connection)",
    );
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Tvf(scan)) => Some(scan.as_ref()),
            _ => None,
        })
        .expect("a TVF scan");
    let r::TableValuedFunctionIdentity::Catalog(function) = &scan.tvf else {
        panic!("a catalog function identity: {:?}", scan.tvf)
    };
    assert_registered(function.as_any(), &catalog.table_valued_function);
    let [
        r::TvfArgument::Model(model),
        r::TvfArgument::Connection(connection),
    ] = &scan.argument_list[..]
    else {
        panic!("a model and a connection argument")
    };
    assert_registered(model.as_any(), &catalog.model);
    assert_registered(connection.as_any(), &catalog.connection);
}

#[test]
fn a_function_call_holds_the_hosts_function() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT ledger_ns.ledger_double(21)");
    let function = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::FunctionCall { function, .. }) => Some(function),
            _ => None,
        })
        .expect("a function call");
    let Function::UserDefined(function) = function else {
        panic!("a user-defined function: {function:?}")
    };
    assert_registered(function.as_any(), &catalog.user_defined_function);
}

#[test]
fn the_simple_catalog_objects_downcast_to_their_own_types() {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
        .with_constant(SimpleConstant::new(["c"], Type::Int64, Value::Int64(1)))
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_model(SimpleModel::new(["m"]))
        .with_connection(SimpleConnection::new(["conn"]))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["tvf"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                    "out",
                    Type::Int64,
                )]),
            }],
            TableValuedFunctionOutput::Fixed(vec![Column::new("out", Type::Int64)]),
        ));

    let table = catalog.find_table(&["t"]).unwrap();
    assert!(table.as_any().is::<SimpleTable>());
    let (constant, _) = catalog.find_constant(&["c"]).unwrap();
    assert!(constant.as_any().is::<SimpleConstant>());
    let graph = catalog.find_property_graph(&["g"]).unwrap();
    assert!(graph.as_any().is::<SimplePropertyGraph>());
    let model = catalog.find_model(&["m"]).unwrap();
    assert!(model.as_any().is::<SimpleModel>());
    let connection = catalog.find_connection(&["conn"]).unwrap();
    assert!(connection.as_any().is::<SimpleConnection>());
    let function = catalog.find_table_valued_function(&["tvf"]).unwrap();
    assert!(function.as_any().is::<SimpleTableValuedFunction>());
}

// `as_any` is a required method of each catalog trait rather than a blanket
// `impl<T: Any> AsAny for T`: such a blanket would also cover `Arc<dyn Table>`, and once a glob
// import brought it into scope, `scan.table.as_any()` would answer the `Arc` instead.
mod with_a_glob_import {
    use super::{HostCatalog, analyzed_against, assert_registered};
    use bigquerysql::resolved::visit::{Node, Visitable};
    use bigquerysql::*;

    #[test]
    fn as_any_still_reaches_the_object_inside_the_arc() {
        let catalog = HostCatalog::new();
        let statement = analyzed_against(&catalog, "SELECT entry FROM ledger");
        let scan = statement
            .descendants()
            .find_map(|node| match node {
                Node::Scan(resolved::Scan::Table(scan)) => Some(scan),
                _ => None,
            })
            .expect("a table scan");
        assert_registered(scan.table.as_any(), &catalog.table);
    }
}
