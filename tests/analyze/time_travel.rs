use super::{assert_cases, tree, tree_with};
use crate::schema::{columns, table};
use crate::stub_function::{function, templated_function};
use bigquerysql::catalog::{
    CatalogError, Constant, SimpleTableValuedFunction, Table, TableSnapshot,
    TableValuedFunctionResult, TableValuedFunctionSignature, UserDefinedFunction,
};
use bigquerysql::{AnalyzeOptions, Catalog, SimpleCatalog, TimeZone, Type, resolved as r};
use std::cell::RefCell;
use std::sync::Arc;

pub(crate) fn catalog() -> SimpleCatalog {
    let time = r::Value::Timestamp(1_789_430_400_000_000);
    let table_function = TableValuedFunctionSignature {
        arguments: Vec::new(),
        result: TableValuedFunctionResult::RelationWithSchema(columns("x INT64")),
    };
    super::catalog()
        .with_table(table("lcc_plain", "x INT64"))
        .with_table(table("p.arr", "x INT64"))
        .with_table(table("tab", "x INT64"))
        .with_function(function("ds.fn() TIMESTAMP"))
        .with_function(function("g(x TIMESTAMP) TIMESTAMP"))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["ds", "tvf"],
            table_function,
        ))
        .with_constant(Constant {
            name: "snapshot_time".to_owned(),
            ty: Type::Timestamp,
            value: Some(time),
        })
}

/// The table path of a snapshot, the type of its expression, and that of its cast.
type Snapshot = (String, Type, Option<Type>);

fn described(snapshot: &TableSnapshot<'_>) -> Snapshot {
    (
        snapshot.table_path.join("."),
        snapshot.expression.ty().clone(),
        snapshot.as_timestamp.map(|cast| cast.ty().clone()),
    )
}

/// A catalog whose table `t` had other columns at every snapshot time, and the name `t_then`.
struct SnapshotReadingCatalog {
    reading: Result<(), CatalogError>,
    request_time_zone: Option<TimeZone>,
    read: RefCell<Vec<Snapshot>>,
    looked_up: RefCell<Vec<Snapshot>>,
}

impl SnapshotReadingCatalog {
    fn answering(reading: Result<(), CatalogError>) -> Self {
        SnapshotReadingCatalog {
            reading,
            request_time_zone: None,
            read: RefCell::new(Vec::new()),
            looked_up: RefCell::new(Vec::new()),
        }
    }
}

impl Catalog for SnapshotReadingCatalog {
    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        match path {
            [.., "t"] => Ok(Arc::new(table("t", "a NUMERIC, c DATE"))),
            _ => Err(CatalogError::NotFound),
        }
    }

    fn find_table_at(&self, snapshot: &TableSnapshot<'_>) -> Result<Arc<dyn Table>, CatalogError> {
        self.looked_up.borrow_mut().push(described(snapshot));
        self.find_table(snapshot.table_path)?;
        Ok(Arc::new(table("t_then", "a INT64, b STRING")))
    }

    fn read_table_snapshot(&self, snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        self.read.borrow_mut().push(described(snapshot));
        self.reading.clone()
    }

    fn request_option_time_zone(&self) -> Option<TimeZone> {
        self.request_time_zone.clone()
    }

    fn find_function(&self, _path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        let body = "(SELECT MAX(b) FROM ds.t FOR SYSTEM_TIME AS OF '2026-01-01')";
        Ok(Arc::new(templated_function(body)))
    }
}

#[test]
fn a_table_with_a_snapshot_has_the_columns_of_that_time() {
    assert_cases(
        |sql| tree(&SnapshotReadingCatalog::answering(Ok(())), sql),
        "
        SELECT * FROM t FOR SYSTEM_TIME AS OF '2026-01-01'
          tree: output_columns: name=a column=t_then.a#1 INT64
          tree: output_columns: name=b column=t_then.b#2 STRING
        SELECT c FROM t FOR SYSTEM_TIME AS OF '2026-01-01'
          Unrecognized name: c at [1:8]
        SELECT b FROM t
          Unrecognized name: b at [1:8]
        SELECT o.b, n.c FROM t AS n JOIN t AS o FOR SYSTEM_TIME AS OF '2026-01-01' ON TRUE
          tree: TableScan table=t path=t alias=n
          tree: TableScan table=t_then path=t
        SELECT c FROM t WHERE EXISTS(SELECT b FROM t FOR SYSTEM_TIME AS OF '2026-01-01')
        WITH w AS (SELECT * FROM t FOR SYSTEM_TIME AS OF '2026-01-01') SELECT b, c FROM w, t
        SELECT b FROM t FOR SYSTEM_TIME AS OF '2026-01-01' TABLESAMPLE SYSTEM (10 PERCENT)
        INSERT INTO t (c) SELECT DATE(b) FROM t FOR SYSTEM_TIME AS OF '2026-01-01'
        CREATE VIEW d.v AS SELECT b FROM t FOR SYSTEM_TIME AS OF '2026-01-01'
        CREATE FUNCTION d.f() AS ((SELECT MAX(b) FROM t FOR SYSTEM_TIME AS OF '2026-01-01'))
        CREATE TABLE d.n CLONE t FOR SYSTEM_TIME AS OF '2026-01-01'
          tree: clone_from: TableScan table=t_then path=t
        CREATE TABLE d.n COPY t FOR SYSTEM_TIME AS OF '2026-01-01'
          tree: copy_from: TableScan table=t_then path=t
        CREATE SNAPSHOT TABLE d.n CLONE t FOR SYSTEM_TIME AS OF '2026-01-01'
          tree: clone_from: TableScan table=t_then path=t
        ",
    );
}

#[test]
fn a_table_is_looked_up_by_the_snapshot_that_the_catalog_accepted() {
    let snapshots = |sql| {
        let catalog = SnapshotReadingCatalog::answering(Ok(()));
        let _ = tree(&catalog, sql);
        (catalog.read.take(), catalog.looked_up.take())
    };
    let of = |path: &str, ty| (path.to_owned(), ty, Some(Type::Timestamp));
    for (sql, accepted) in [
        ("SELECT * FROM t FOR SYSTEM_TIME AS OF '2026-01-01'", "t"),
        (
            "CREATE TABLE d.n CLONE t FOR SYSTEM_TIME AS OF '2026-01-01'",
            "t",
        ),
        // The body of a templated function names a table of the function's project.
        ("SELECT f(1)", "p.ds.t"),
    ] {
        let accepted = vec![of(accepted, Type::String)];
        assert_eq!(snapshots(sql), (accepted.clone(), accepted), "for `{sql}`");
    }
    let of_a_wrong_type = "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_DATE()";
    let accepted = vec![of("t", Type::Date)];
    assert_eq!(snapshots(of_a_wrong_type), (accepted.clone(), accepted));
}

#[test]
fn a_snapshots_literals_are_in_the_time_zone_of_the_request() {
    let options = AnalyzeOptions {
        default_time_zone: TimeZone::parse("+01").unwrap(),
        ..AnalyzeOptions::default()
    };
    let mut catalog = SnapshotReadingCatalog::answering(Ok(()));
    assert_cases(
        |sql| tree_with(&catalog, &options, sql),
        "
        SELECT a FROM t FOR SYSTEM_TIME AS OF TIMESTAMP '1970-01-01'
          tree: for_system_time_expr=Literal(Timestamp(-3600000000), TIMESTAMP, has_explicit_type)
        SELECT a FROM t FOR SYSTEM_TIME AS OF '1970-01-01'
          tree: for_system_time_expr=Literal(Timestamp(-3600000000), TIMESTAMP)
        ",
    );
    catalog.request_time_zone = TimeZone::parse("-08");
    assert_cases(
        |sql| tree_with(&catalog, &options, sql),
        "
        SELECT TIMESTAMP '1970-01-01' FROM t FOR SYSTEM_TIME AS OF TIMESTAMP '1970-01-01'
          tree: expr=Literal(Timestamp(-3600000000), TIMESTAMP, has_explicit_type)
          tree: for_system_time_expr=Literal(Timestamp(28800000000), TIMESTAMP, has_explicit_type)
        SELECT a FROM t FOR SYSTEM_TIME AS OF '1970-01-01'
          tree: for_system_time_expr=Literal(Timestamp(28800000000), TIMESTAMP)
        SELECT a FROM t FOR SYSTEM_TIME AS OF TIMESTAMP_ADD('1970-01-01', INTERVAL 1 HOUR)
          tree: Literal(Timestamp(28800000000), TIMESTAMP)
        SELECT a FROM t FOR SYSTEM_TIME AS OF TIMESTAMP '1970-01-01 00:00:00+00'
          tree: for_system_time_expr=Literal(Timestamp(0), TIMESTAMP, has_explicit_type)
        CREATE TABLE d.n CLONE t FOR SYSTEM_TIME AS OF CAST('1970-01-01' AS TIMESTAMP)
          tree: for_system_time_expr=Literal(Timestamp(28800000000), TIMESTAMP, has_explicit_type)
        CREATE TABLE d.n CLONE t FOR SYSTEM_TIME AS OF '1970-01-01'
          tree: for_system_time_expr=Literal(Timestamp(28800000000), TIMESTAMP)
        UNDROP SCHEMA d FOR SYSTEM_TIME AS OF TIMESTAMP '1970-01-01'
          tree: Literal(Timestamp(-3600000000), TIMESTAMP, has_explicit_type)
        UNDROP SCHEMA d FOR SYSTEM_TIME AS OF '1970-01-01'
          tree: Literal(Timestamp(-3600000000), TIMESTAMP)
        ",
    );
}

#[test]
fn a_catalog_reads_a_snapshot_before_the_type_rules() {
    // The catalog's refusal is unpositioned and outranks every rule after it.
    let refused = "the value the catalog refused";
    let refusing = SnapshotReadingCatalog::answering(Err(CatalogError::Failed(refused.into())));
    assert_cases(
        |sql| tree(&refusing, sql),
        "
        SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)
          CatalogFailure: the value the catalog refused
        SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0
          CatalogFailure: the value the catalog refused
        SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()
          CatalogFailure: the value the catalog refused
        CREATE TABLE d.t2 CLONE t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)
          CatalogFailure: the value the catalog refused
        ",
    );
    // The catalog is handed the cast to TIMESTAMP exactly when one exists.
    assert_eq!(
        *refusing.read.borrow(),
        [
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Float64, None),
            ("t".to_owned(), Type::Timestamp, Some(Type::Timestamp)),
            ("t".to_owned(), Type::Date, Some(Type::Timestamp)),
        ],
    );
    assert_eq!(*refusing.looked_up.borrow(), []);

    // A catalog that accepts the snapshot leaves the NULL, missing cast and type rules.
    let accepting = SnapshotReadingCatalog::answering(Ok(()));
    assert_cases(
        |sql| tree(&accepting, sql),
        "
        SELECT * FROM t FOR SYSTEM_TIME AS OF CAST('x' AS DATE)
          FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]
        SELECT * FROM t FOR SYSTEM_TIME AS OF NULL
          'FOR SYSTEM_TIME AS OF' expression for table 't' is NULL.
        SELECT * FROM t FOR SYSTEM_TIME AS OF 1/0
          'FOR SYSTEM_TIME AS OF' expression for table 't' cannot be evaluated to a valid TIMESTAMP value: Unsupported cast from FLOAT64 to TIMESTAMP
        SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()
        ",
    );

    // A catalog that finds no table leaves the lookup to the scan, after the NULL, missing cast and
    // type rules.
    let missing = SnapshotReadingCatalog::answering(Err(CatalogError::NotFound));
    assert_cases(
        |sql| tree(&missing, sql),
        "
        SELECT * FROM u FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()
          Table not found: u at [1:15]
        SELECT * FROM u FOR SYSTEM_TIME AS OF CAST('x' AS DATE)
          FOR SYSTEM_TIME AS OF must be of type TIMESTAMP but was of type DATE at [1:39]
        SELECT * FROM u FOR SYSTEM_TIME AS OF NULL
          'FOR SYSTEM_TIME AS OF' expression for table 'u' is NULL.
        ",
    );
}
