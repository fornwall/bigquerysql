use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{assert_analysis_error, assert_replies_against, catalog, err, resolved};
use bigquerysql::Error;
use bigquerysql::analyze;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalysisKind, SimpleCatalog, Type,
    catalog::{CatalogError, Constant},
};
use std::sync::Arc;

#[test]
fn a_bare_column_reference_is_passed_through_unprojected() {
    for sql in ["SELECT x FROM t", "SELECT (x) FROM t"] {
        assert_eq!(
            resolved(sql).trim_end(),
            "\
QueryStmt
  output_columns:
    x := t.x#1 [INT64]
  ProjectScan [t.x#1]
    TableScan(t) [t.x#1] column_index_list=[0]",
            "{sql}"
        );
    }
}

fn table_scans(stmt: &bigquerysql::resolved::Statement) -> Vec<&bigquerysql::resolved::TableScan> {
    use bigquerysql::resolved as r;
    stmt.descendants()
        .filter_map(|node| match node {
            Node::Scan(r::Scan::Table(t)) => Some(&**t),
            _ => None,
        })
        .collect()
}

#[test]
fn a_table_scan_resolves_its_own_column_index_list() {
    for sql in [
        "SELECT label FROM t",
        "SELECT 1 FROM t",
        "SELECT * FROM t",
        "SELECT t.x, u.label FROM t JOIN t AS u ON t.x = u.x",
        "SELECT label FROM t WHERE x > 0 ORDER BY label LIMIT 1",
    ] {
        let stmt = analyze(sql, &catalog()).expect("resolves").into_statement();
        let scans = table_scans(&stmt);
        assert!(!scans.is_empty(), "{sql} should scan a table");
        for scan in scans {
            assert_eq!(
                scan.column_list.len(),
                scan.column_index_list.len(),
                "{sql}: the two lists are matched 1:1",
            );
            for (i, column) in scan.column_list.iter().enumerate() {
                let catalog_column = scan
                    .catalog_column(i)
                    .unwrap_or_else(|| panic!("{sql}: column_index_list[{i}] is out of range"));
                assert_eq!(catalog_column.name(), &*column.name, "{sql}, column {i}");
                assert_eq!(*catalog_column.ty(), column.ty, "{sql}, column {i}");
            }
        }
    }
}

#[test]
fn a_table_scan_carries_the_handle_the_catalog_returned() {
    use bigquerysql::Catalog;

    let catalog = catalog();
    let stmt = analyze("SELECT x FROM t", &catalog)
        .expect("resolves")
        .into_statement();
    let scans = table_scans(&stmt);
    let [scan] = scans.as_slice() else {
        panic!("one table scan");
    };
    let looked_up = catalog.find_table(&["t"]).expect("t is in the catalog");
    assert!(
        std::sync::Arc::ptr_eq(&scan.table, &looked_up),
        "the scan's table is the catalog's, by identity and not by name",
    );
    let aliased = catalog
        .find_table(&["dataset", "T"])
        .expect("SimpleCatalog resolves by the final component");
    assert!(
        std::sync::Arc::ptr_eq(&looked_up, &aliased),
        "two paths resolving to one logical table share the canonical handle",
    );

    drop(catalog);
    assert_eq!(scan.table.name(), "t");
}

#[test]
fn a_catalog_that_could_not_answer_says_so_in_its_own_words() {
    struct Unreachable;
    impl CatalogAnswers for Unreachable {
        fn unanswered(&self, path: &[&str]) -> CatalogError {
            CatalogError::Failed(
                format!("Deadline exceeded fetching metadata for {}", path.join("."),).into(),
            )
        }
    }

    let err = analyze("SELECT x FROM ds.t", &StubCatalog(Unreachable))
        .expect_err("the catalog could not be asked");
    assert_eq!(
        err.upstream_string(),
        "ERROR: Deadline exceeded fetching metadata for ds.t [at 1:15]",
    );

    let err = analyze("SELECT x FROM ds.t", &SimpleCatalog::new()).expect_err("no such table");
    assert_eq!(
        err.upstream_string(),
        "ERROR: Table not found: ds.t [at 1:15]",
    );

    assert_replies_against(
        &SimpleCatalog::new(),
        &[
            (
                "DELETE `googlesql_test.KeyValueStruct` WHERE key > 1",
                "ERROR: Table not found: `googlesql_test.KeyValueStruct` [at 1:8]",
            ),
            (
                "SELECT * FROM `a b`",
                "ERROR: Table not found: `a b` [at 1:15]",
            ),
        ],
        Error::upstream_string,
    );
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
            .unresolved_table_path()
            .expect("a missing table names the path it was looked up under")
            .iter()
            .map(Box::as_ref)
            .collect();
        assert_eq!(carried, asked);
    }

    let err = analyze("SELECT nosuchname", &SimpleCatalog::new()).expect_err("no such name");
    assert_eq!(err.unresolved_table_path(), None);
}

#[test]
fn an_unknown_name_still_reports_unrecognized_name() {
    let err = err("SELECT nosuchname");
    assert_eq!(err.analysis_kind(), Some(AnalysisKind::NameNotFound));
    assert_eq!(
        err.upstream_string(),
        "ERROR: Unrecognized name: nosuchname [at 1:8]",
    );
}

#[test]
fn a_constant_lookup_that_fails_is_not_a_missing_name() {
    struct Outage;
    impl CatalogAnswers for Outage {
        fn unanswered(&self, _path: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }

        fn find_type(&self, _path: &[&str]) -> Result<Type, CatalogError> {
            Err(CatalogError::Failed("Deadline exceeded".into()))
        }

        fn find_constant(
            &self,
            _path: &[&str],
        ) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
            Err(CatalogError::Failed("Deadline exceeded".into()))
        }
    }

    let err = analyze("SELECT whatever", &StubCatalog(Outage))
        .expect_err("the catalog could not be asked");
    assert_eq!(err.analysis_kind(), Some(AnalysisKind::CatalogFailure));
    assert_eq!(err.upstream_string(), "ERROR: Deadline exceeded [at 1:8]");

    let err = analyze("SELECT CAST(NULL AS Whatever)", &StubCatalog(Outage))
        .expect_err("the type catalog could not be asked");
    assert_eq!(err.analysis_kind(), Some(AnalysisKind::CatalogFailure));
    assert_eq!(err.upstream_string(), "ERROR: Deadline exceeded [at 1:21]");
}

#[test]
fn a_query_body_the_resolver_cannot_answer_raises_an_analysis_error() {
    assert_analysis_error(&[
        "SELECT x FROM missing",
        "SELECT nope FROM t",
        "SELECT 1 + label FROM t",
        "SELECT 1 + 'a'",
        "SELECT x FROM t WHERE x",
        "SELECT *",
    ]);
}
