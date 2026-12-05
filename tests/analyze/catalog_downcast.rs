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
use std::sync::Arc;

const TABLE_SERIAL: u64 = 8_101;
const CONSTANT_SERIAL: u64 = 8_102;
const PROPERTY_GRAPH_SERIAL: u64 = 8_103;
const MODEL_SERIAL: u64 = 8_104;
const CONNECTION_SERIAL: u64 = 8_105;
const TABLE_VALUED_FUNCTION_SERIAL: u64 = 8_106;
const USER_DEFINED_FUNCTION_SERIAL: u64 = 8_107;

const WHY_HOST_OBJECT_IS_RECOVERABLE: &str = "the analyzer puts the very object the host registered into the resolved tree, so a host \
     recovers it by naming its own type again rather than resolving the name a second time; \
     every call is `node.field.as_any()` on the `Arc<dyn _>` the resolved node holds, because \
     an `as_any` on the smart pointer would win the autoderef probe and answer `None`";

#[derive(Debug)]
struct HostTable {
    serial: u64,
    columns: Vec<Column>,
}

impl Table for HostTable {
    fn as_any(&self) -> &dyn std::any::Any {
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
    serial: u64,
    name_path: Vec<String>,
    ty: Type,
    value: Value,
}

impl Constant for HostConstant {
    fn is_script_variable(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn ty(&self) -> &Type {
        &self.ty
    }

    fn value(&self) -> Option<&Value> {
        Some(&self.value)
    }
}

#[derive(Debug)]
struct HostPropertyGraph {
    serial: u64,
    name_path: Vec<String>,
}

impl PropertyGraph for HostPropertyGraph {
    fn as_any(&self) -> &dyn std::any::Any {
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
        format!("host catalog {} has no label {name}", self.serial)
    }
}

#[derive(Debug)]
struct HostModel {
    serial: u64,
    name_path: Vec<String>,
}

impl Model for HostModel {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }
}

#[derive(Debug)]
struct HostConnection {
    serial: u64,
    name_path: Vec<String>,
}

impl Connection for HostConnection {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }
}

#[derive(Debug)]
struct HostTableValuedFunction {
    serial: u64,
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
}

impl TableValuedFunction for HostTableValuedFunction {
    fn as_any(&self) -> &dyn std::any::Any {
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
            TableValuedFunctionResult::AnyRelation => {
                unreachable!("the only signature this fixture registers declares its schema")
            }
        }
    }
}

#[derive(Debug)]
struct HostUserDefinedFunction {
    serial: u64,
    name_path: Vec<String>,
    signatures: Vec<UserDefinedFunctionSignature>,
}

impl UserDefinedFunction for HostUserDefinedFunction {
    fn as_any(&self) -> &dyn std::any::Any {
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
                serial: TABLE_SERIAL,
                columns: vec![Column::new("entry", Type::Int64)],
            }),
            constant: Arc::new(HostConstant {
                serial: CONSTANT_SERIAL,
                name_path: vec!["ledger_epoch".to_owned()],
                ty: Type::Int64,
                value: Value::Int64(1978),
            }),
            property_graph: Arc::new(HostPropertyGraph {
                serial: PROPERTY_GRAPH_SERIAL,
                name_path: vec!["ledger_graph".to_owned()],
            }),
            model: Arc::new(HostModel {
                serial: MODEL_SERIAL,
                name_path: vec!["ledger_model".to_owned()],
            }),
            connection: Arc::new(HostConnection {
                serial: CONNECTION_SERIAL,
                name_path: vec!["ledger_connection".to_owned()],
            }),
            table_valued_function: Arc::new(HostTableValuedFunction {
                serial: TABLE_VALUED_FUNCTION_SERIAL,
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
                serial: USER_DEFINED_FUNCTION_SERIAL,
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

#[test]
fn a_resolved_table_scan_carries_the_hosts_own_table_object() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT entry FROM ledger");
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Table(scan)) => Some(scan),
            _ => None,
        })
        .expect("`FROM ledger` resolves to a table scan");

    let recovered = scan
        .table
        .as_any()
        .downcast_ref::<HostTable>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(
        recovered.serial, TABLE_SERIAL,
        "`serial` is state no method of `Table` can report, so reading it back proves the \
         resolved scan holds the registered object itself rather than something rebuilt from its \
         name"
    );
    assert!(
        std::ptr::eq(recovered, &*catalog.table),
        "and the same allocation, which is the identity `impl PartialEq for dyn Constant` \
         already assumes when it compares catalog objects by address"
    );
}

#[test]
fn a_resolved_constant_reference_carries_the_hosts_own_constant_object() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT ledger_epoch");
    let constant = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::Constant { constant, .. }) => Some(constant),
            _ => None,
        })
        .expect("a bare name the catalog answers for resolves to a constant reference");

    let recovered = constant
        .as_any()
        .downcast_ref::<HostConstant>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(
        recovered.serial, CONSTANT_SERIAL,
        "`Constant` reports a name path, a type and a value and nothing else, so a serial read \
         back through the resolved tree can only have come from the registered object"
    );
    assert!(
        std::ptr::eq(recovered, &*catalog.constant),
        "and from that object's own allocation"
    );
}

#[test]
fn a_resolved_graph_table_scan_carries_the_hosts_own_property_graph_object() {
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
        .expect("GRAPH_TABLE resolves to a graph table scan");

    let recovered = scan
        .property_graph
        .as_any()
        .downcast_ref::<HostPropertyGraph>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(recovered.serial, PROPERTY_GRAPH_SERIAL);
    assert!(std::ptr::eq(recovered, &*catalog.property_graph));
}

#[test]
fn a_resolved_tvf_scan_carries_the_hosts_own_function_model_and_connection_objects() {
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
        .expect("a table-valued function call resolves to a TVF scan");

    let r::TableValuedFunctionIdentity::Catalog(function) = &scan.tvf else {
        panic!("a call the catalog answered for carries the catalog's own identity")
    };
    let recovered = function
        .as_any()
        .downcast_ref::<HostTableValuedFunction>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(recovered.serial, TABLE_VALUED_FUNCTION_SERIAL);
    assert!(std::ptr::eq(recovered, &*catalog.table_valued_function));

    let r::TvfArgument::Model(model) = &scan.argument_list[0] else {
        panic!("MODEL <path> fills the first slot")
    };
    let recovered = model
        .as_any()
        .downcast_ref::<HostModel>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(recovered.serial, MODEL_SERIAL);
    assert!(std::ptr::eq(recovered, &*catalog.model));

    let r::TvfArgument::Connection(connection) = &scan.argument_list[1] else {
        panic!("CONNECTION <path> fills the second slot")
    };
    let recovered = connection
        .as_any()
        .downcast_ref::<HostConnection>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(recovered.serial, CONNECTION_SERIAL);
    assert!(std::ptr::eq(recovered, &*catalog.connection));
}

#[test]
fn a_resolved_call_of_a_catalog_function_carries_the_hosts_own_function_object() {
    let catalog = HostCatalog::new();
    let statement = analyzed_against(&catalog, "SELECT ledger_ns.ledger_double(21)");
    let function = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(r::Expr::FunctionCall { function, .. }) => Some(function),
            _ => None,
        })
        .expect("a name the catalog answers for resolves to a function call");

    let Function::UserDefined(function) = function else {
        panic!(
            "`ledger_ns.ledger_double` is no builtin, so the call carries the catalog's own handle"
        )
    };
    let recovered = function
        .as_any()
        .downcast_ref::<HostUserDefinedFunction>()
        .expect(WHY_HOST_OBJECT_IS_RECOVERABLE);
    assert_eq!(recovered.serial, USER_DEFINED_FUNCTION_SERIAL);
    assert!(std::ptr::eq(recovered, &*catalog.user_defined_function));
}

#[test]
fn the_shipped_catalog_objects_recover_their_own_concrete_types_too() {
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

    let table = catalog.find_table(&["t"]).expect("registered");
    assert!(
        table.as_any().downcast_ref::<SimpleTable>().is_some(),
        "the affordance is the trait's, so every implementor the crate ships answers through it \
         as well — and reaching each object through the `Arc<dyn _>` the catalog returns is the \
         other half of what a host does"
    );
    let (constant, _) = catalog.find_constant(&["c"]).expect("registered");
    assert!(constant.as_any().downcast_ref::<SimpleConstant>().is_some());
    let graph = catalog.find_property_graph(&["g"]).expect("registered");
    assert!(
        graph
            .as_any()
            .downcast_ref::<SimplePropertyGraph>()
            .is_some()
    );
    let model = catalog.find_model(&["m"]).expect("registered");
    assert!(model.as_any().downcast_ref::<SimpleModel>().is_some());
    let connection = catalog.find_connection(&["conn"]).expect("registered");
    assert!(
        connection
            .as_any()
            .downcast_ref::<SimpleConnection>()
            .is_some()
    );
    let function = catalog
        .find_table_valued_function(&["tvf"])
        .expect("registered");
    assert!(
        function
            .as_any()
            .downcast_ref::<SimpleTableValuedFunction>()
            .is_some()
    );
}

mod a_host_that_imports_the_whole_crate {
    use super::{HostCatalog, HostTable, TABLE_SERIAL, analyzed_against};
    use bigquerysql::resolved::visit::{Node, Visitable};
    use bigquerysql::*;

    #[test]
    fn still_reaches_the_object_and_not_the_arc_around_it() {
        let catalog = HostCatalog::new();
        let statement = analyzed_against(&catalog, "SELECT entry FROM ledger");
        let scan = statement
            .descendants()
            .find_map(|node| match node {
                Node::Scan(resolved::Scan::Table(scan)) => Some(scan),
                _ => None,
            })
            .expect("`FROM ledger` resolves to a table scan");

        let recovered = scan
            .table
            .as_any()
            .downcast_ref::<HostTable>()
            .unwrap_or_else(|| {
                panic!(
                    "`as_any` is a required method of each of the seven traits rather than \
                     one blanket `impl<T: Any> AsAny for T`, because that blanket also \
                     implements `AsAny` for `Arc<dyn Table>` and wins the probe at autoderef \
                     depth 0, answering `None` rather than an error once a glob import brings \
                     the supertrait into scope"
                )
            });
        assert_eq!(recovered.serial, TABLE_SERIAL);
    }
}
