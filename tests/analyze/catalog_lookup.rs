use super::analyzed_against;
use crate::schema::table;
use bigquerysql::catalog::{
    CatalogError, CatalogFailure, Constant, ConstantEvaluation, ConstantEvaluator,
    MaterializedViewPredicate, Table, TableSnapshot,
};
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable as _};
use bigquerysql::{AnalysisKind, Catalog, ErrorKind, SimpleCatalog, analyze};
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
    TableAtSnapshot,
    Constant(ConstantEvaluator),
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

    fn find_table_at(&self, snapshot: &TableSnapshot<'_>) -> Result<Arc<dyn Table>, CatalogError> {
        self.check(CallSite::TableAtSnapshot)?;
        self.find_table(snapshot.table_path)
    }

    fn evaluate_constant(
        &self,
        _value: &r::Expr,
        evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogError> {
        self.check(CallSite::Constant(evaluator))?;
        Ok(ConstantEvaluation::NotEvaluated)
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
            CallSite::TableAtSnapshot,
            "SELECT * FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        ),
        (
            CallSite::Constant(ConstantEvaluator::Request),
            "CREATE TABLE d.t OPTIONS(kms_key_name = REVERSE('')) AS SELECT 1 x",
        ),
        (
            CallSite::Constant(ConstantEvaluator::Statement),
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
        (
            "SELECT x FROM ds.t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            vec!["ds", "t"],
        ),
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
fn a_failed_table_lookup_carries_the_path_the_catalog_was_asked_for() {
    for (site, sql) in [
        (CallSite::Table, "SELECT x FROM ds.t"),
        (
            CallSite::TableAtSnapshot,
            "SELECT x FROM ds.t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        ),
        (
            CallSite::TableAtSnapshot,
            "CREATE TABLE ds.copy CLONE ds.t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
        ),
    ] {
        let failure = CatalogFailure::from_error(Refusal(1));
        let err = analyze(sql, &FailingCatalog { site, failure }).expect_err("the lookup fails");
        assert_eq!(
            err.object_path(),
            Some(["ds", "t"].map(Box::from).as_slice()),
            "for `{sql}`"
        );
    }
}

#[test]
fn a_constant_lookup_that_fails_is_not_a_missing_name() {
    struct Outage;
    impl Catalog for Outage {
        fn find_constant(&self, _name: &str) -> Result<Arc<Constant>, CatalogError> {
            Err(CatalogError::Failed("Deadline exceeded".into()))
        }
    }

    let err = analyze("SELECT whatever", &Outage).expect_err("the catalog could not be asked");
    assert_eq!(
        err.kind(),
        ErrorKind::Analysis(AnalysisKind::CatalogFailure)
    );
    assert_eq!(err.to_string(), "Deadline exceeded at [1:8]");
}

#[test]
fn a_missing_partition_filter_comes_before_the_errors_of_a_result() {
    struct RequiresFilters;
    impl Catalog for RequiresFilters {
        fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            Ok(Arc::new(table("t", "x INT64")))
        }

        fn check_partition_filters(&self, _statement: &r::Statement) -> bigquerysql::Result<()> {
            Err(CatalogFailure::from("no filter").into())
        }
    }

    let outcome = |sql: &str| {
        analyze(sql, &RequiresFilters).map_or_else(|error| error.to_string(), |_| String::new())
    };
    let deep = format!("{}x{}", "STRUCT(".repeat(15), " AS f)".repeat(15));
    let full_join = "t FULL JOIN (SELECT 1 AS z) ON x > z";
    // Measured, 2026-12-25.
    for sql in [
        format!("SELECT x FROM {full_join}"),
        "SELECT LEAD(x, 1, x + 1) OVER (ORDER BY x) FROM t".to_owned(),
        "SELECT x AS `a!b` FROM t".to_owned(),
        format!("SELECT {deep} AS y FROM t"),
        "SELECT AS VALUE x FROM t".to_owned(),
        "CREATE TABLE d.n CLUSTER BY x, a, b, c, e AS SELECT x, 1 a, 2 b, 3 c, 4 e FROM t"
            .to_owned(),
        "MERGE t USING (SELECT 1 AS z) ON x > z WHEN NOT MATCHED THEN INSERT (x) VALUES (1) \
         WHEN NOT MATCHED BY SOURCE THEN DELETE"
            .to_owned(),
    ] {
        assert_eq!(outcome(&sql), "no filter", "{sql}");
    }
    for (sql, error) in [
        ("SELECT x FROM t".to_owned(), ""),
        (
            "SELECT SAFE.SUM(x) FROM t".to_owned(),
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            format!(
                "EXPORT DATA OPTIONS(uri = 'gs://b/a-*.json', format = 'JSON', header = true) \
                 AS SELECT x FROM {full_join}"
            ),
            "Header flag cannot be specified for format 'json'.",
        ),
    ] {
        assert_eq!(outcome(&sql), error, "{sql}");
    }
}
