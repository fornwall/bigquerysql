use super::{assert_cases, tree};
use crate::schema::table;
use bigquerysql::catalog::{CatalogError, Constant, Table, TableSnapshot};
use bigquerysql::{Catalog, SimpleCatalog, Type, resolved as r};
use std::cell::RefCell;
use std::sync::Arc;

pub(crate) fn catalog() -> SimpleCatalog {
    let time = r::Value::Timestamp(1_789_430_400_000_000);
    super::catalog()
        .with_table(table("lcc_plain", "x INT64"))
        .with_table(table("p.arr", "x INT64"))
        .with_table(table("tab", "x INT64"))
        .with_constant(Constant {
            name: "snapshot_time".to_owned(),
            ty: Type::Timestamp,
            value: Some(time),
        })
}

struct SnapshotReadingCatalog {
    table: Arc<dyn Table>,
    reading: Result<(), CatalogError>,
    read: RefCell<Vec<(String, Type, Option<Type>)>>,
}

impl SnapshotReadingCatalog {
    fn answering(reading: Result<(), CatalogError>) -> Self {
        SnapshotReadingCatalog {
            table: Arc::new(table("t", "x INT64")),
            reading,
            read: RefCell::new(Vec::new()),
        }
    }
}

impl Catalog for SnapshotReadingCatalog {
    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        match path {
            ["t"] => Ok(Arc::clone(&self.table)),
            _ => Err(CatalogError::NotFound),
        }
    }

    fn read_table_snapshot(&self, snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        self.read.borrow_mut().push((
            snapshot.table_path.join("."),
            snapshot.expression.ty().clone(),
            snapshot.as_timestamp.map(|cast| cast.ty().clone()),
        ));
        self.reading.clone()
    }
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
