use super::analyzed_against;
use crate::schema::{columns, table};
use bigquerysql::catalog::{
    CatalogError, CatalogFailure, Constant, DdlOptionEvaluation, MaterializedViewPredicate,
    SimpleConnection, SimpleConstant, SimpleModel, SimplePropertyGraph, SimpleTableValuedFunction,
    Table, TableSnapshot, TableValuedFunctionArgument, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::resolved::visit::{Node, Visitable as _};
use bigquerysql::resolved::{self as r, Value};
use bigquerysql::{AnalysisKind, Catalog, ErrorKind, SimpleCatalog, SimpleTable, Type, analyze};
use std::error::Error as _;
use std::fmt;
use std::sync::Arc;

#[derive(Debug)]
struct Refusal(u8);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("caller failure")
    }
}

impl std::error::Error for Refusal {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallSite {
    Table,
    Snapshot,
    RequestOption,
    DdlOption,
    Predicate,
}

struct FailingCatalog {
    site: CallSite,
    failure: CatalogFailure,
}

impl FailingCatalog {
    fn check(&self, site: CallSite) -> Result<(), CatalogError> {
        if self.site == site {
            Err(CatalogError::Failed(self.failure.clone()))
        } else {
            Ok(())
        }
    }
}

impl Catalog for FailingCatalog {
    fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.check(CallSite::Table)?;
        Ok(Arc::new(table("t", "x INT64")))
    }

    fn read_table_snapshot(&self, _snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        self.check(CallSite::Snapshot)
    }

    fn evaluate_request_option(
        &self,
        _option: &r::ResolvedOption,
    ) -> Result<Option<r::Value>, CatalogError> {
        self.check(CallSite::RequestOption)?;
        Ok(None)
    }

    fn evaluate_ddl_option(&self, _value: &r::Expr) -> Result<DdlOptionEvaluation, CatalogError> {
        self.check(CallSite::DdlOption)?;
        Ok(DdlOptionEvaluation::NotEvaluated)
    }

    fn materialized_view_predicate(
        &self,
        _value: &r::Expr,
    ) -> Result<Option<MaterializedViewPredicate>, CatalogError> {
        self.check(CallSite::Predicate)?;
        Ok(None)
    }
}

#[test]
fn a_catalog_failure_keeps_the_callers_error_through_cloning() {
    for (site, sql) in [
        (CallSite::Table, "SELECT * FROM t"),
        (
            CallSite::Snapshot,
            "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        ),
        (
            CallSite::RequestOption,
            "CREATE TABLE d.t OPTIONS(kms_key_name = REVERSE('')) AS SELECT 1 x",
        ),
        (
            CallSite::DdlOption,
            "CREATE TABLE d.t (x INT64 OPTIONS(description = REVERSE('a')))",
        ),
        (
            CallSite::Predicate,
            "CREATE MATERIALIZED VIEW d.mv AS SELECT x FROM t WHERE x = 1",
        ),
    ] {
        let first = CatalogFailure::from_error(Refusal(1));
        let second = CatalogFailure::from_error(Refusal(2));
        let analyze = |failure: CatalogFailure| {
            let catalog = FailingCatalog { site, failure };
            super::request(sql, &catalog).unwrap_err()
        };
        let first_error = analyze(first.clone());
        let second_error = analyze(second);
        assert_eq!(
            first_error.kind(),
            ErrorKind::Analysis(AnalysisKind::CatalogFailure),
            "for `{sql}`: {first_error}"
        );
        assert_eq!(first_error.message(), second_error.message(), "for `{sql}`");
        assert_ne!(first_error, second_error, "for `{sql}`");
        let clone = first_error.clone();
        drop(first_error);
        let cause = clone
            .catalog_cause()
            .unwrap()
            .downcast_ref::<Refusal>()
            .unwrap();
        assert_eq!(cause.0, 1, "for `{sql}`");
        assert!(
            std::ptr::eq(cause, first.downcast_ref::<Refusal>().unwrap()),
            "for `{sql}`"
        );
        assert!(std::ptr::eq(
            cause,
            clone
                .source()
                .unwrap()
                .source()
                .unwrap()
                .downcast_ref::<Refusal>()
                .unwrap(),
        ));
        assert_eq!(
            second_error
                .catalog_cause()
                .unwrap()
                .downcast_ref::<Refusal>()
                .unwrap()
                .0,
            2,
            "for `{sql}`"
        );
    }
}

#[test]
fn a_table_scan_holds_the_table_the_catalog_returned() {
    let catalog = SimpleCatalog::new().with_table(table("t", "x INT64"));
    let statement = analyzed_against(&catalog, "SELECT x FROM t");
    let scanned = statement.descendants().find_map(|node| match node {
        Node::Scan(r::Scan::Table(scan)) => Some(&scan.table),
        _ => None,
    });
    // SimpleCatalog resolves by the final component, so both paths share one handle.
    let found = catalog.find_table(&["dataset", "T"]).unwrap();
    assert!(Arc::ptr_eq(scanned.expect("a table scan"), &found));
}

#[test]
fn a_missing_table_carries_the_path_the_catalog_was_asked_for() {
    for (sql, asked) in [
        ("SELECT x FROM ds.t", vec!["ds", "t"]),
        ("SELECT x FROM `p.ds.t`", vec!["p.ds.t"]),
        ("SELECT * FROM `a b`", vec!["a b"]),
    ] {
        let err = analyze(sql, &SimpleCatalog::new()).expect_err("no such table");
        let carried: Vec<&str> = err
            .object_path()
            .expect("a missing table names the path it was looked up under")
            .iter()
            .map(Box::as_ref)
            .collect();
        assert_eq!(carried, asked);
    }

    let err = analyze("SELECT nosuchname", &SimpleCatalog::new()).expect_err("no such name");
    assert_eq!(err.object_path(), None);
}

#[test]
fn a_constant_lookup_that_fails_is_not_a_missing_name() {
    struct Outage;
    impl Catalog for Outage {
        fn find_constant(
            &self,
            _path: &[&str],
        ) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
            Err(CatalogError::Failed("Deadline exceeded".into()))
        }
    }

    let err = analyze("SELECT whatever", &Outage).expect_err("the catalog could not be asked");
    assert_eq!(
        err.kind(),
        ErrorKind::Analysis(AnalysisKind::CatalogFailure)
    );
    assert_eq!(err.upstream_string(), "ERROR: Deadline exceeded [at 1:8]");
}

#[test]
fn the_simple_catalog_objects_downcast_to_their_own_types() {
    let catalog = SimpleCatalog::new()
        .with_table(table("t", "x INT64"))
        .with_constant(SimpleConstant::new(["c"], Type::Int64, Value::Int64(1)))
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_model(SimpleModel::new(["m"]))
        .with_connection(SimpleConnection::new(["conn"]))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["tvf"],
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::RelationWithSchema(columns("out INT64")),
            },
            TableValuedFunctionOutput::Fixed(columns("out INT64")),
        ));

    let table = catalog.find_table(&["t"]).unwrap();
    assert!(table.downcast_ref::<SimpleTable>().is_some());
    let (constant, _) = catalog.find_constant(&["c"]).unwrap();
    assert!(constant.downcast_ref::<SimpleConstant>().is_some());
    let graph = catalog.find_property_graph(&["g"]).unwrap();
    assert!(graph.downcast_ref::<SimplePropertyGraph>().is_some());
    let model = catalog.find_model(&["m"]).unwrap();
    assert!(model.downcast_ref::<SimpleModel>().is_some());
    let connection = catalog.find_connection(&["conn"]).unwrap();
    assert!(connection.downcast_ref::<SimpleConnection>().is_some());
    let function = catalog.find_table_valued_function(&["tvf"]).unwrap();
    assert!(
        function
            .downcast_ref::<SimpleTableValuedFunction>()
            .is_some()
    );
}
