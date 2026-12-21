use super::{analyzed_against, tree_with};
use super::{
    assert_cases,
    catalog_stub::{CatalogAnswers, StubCatalog},
    tree,
};
use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, SimpleCatalog, SimpleTable, StoredBodies, Type,
    catalog::{CatalogError, StoredBodyRead, Table, TableKind},
};
use std::cell::Cell;
use std::sync::Arc;

/// BigQuery's error for a read of a view whose body holds `SAFE.LENGTH('a')`.
const BODY_ERROR: &str = "SAFE with function length is not supported.";

#[derive(Debug)]
struct View(Vec<Column>);

impl Table for View {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name(&self) -> &str {
        "v"
    }

    fn columns(&self) -> &[Column] {
        &self.0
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

    fn kind(&self) -> Option<TableKind> {
        Some(TableKind::View)
    }
}

/// A catalog whose view `v` fails every read of its body.
#[derive(Default)]
struct FailingView {
    reads: Cell<usize>,
}

impl CatalogAnswers for FailingView {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        match path {
            ["v"] => Ok(Arc::new(View(vec![Column::new("a", Type::Int64)]))),
            _ => Err(CatalogError::NotFound),
        }
    }

    fn read_stored_body(&self, body: StoredBodyRead<'_>) -> bigquerysql::Result<()> {
        let view = match body {
            StoredBodyRead::View(view) => view,
            StoredBodyRead::NamedView { .. } => return Ok(()),
            _ => panic!("only a view is read here, not {body:?}"),
        };
        assert_eq!(view.name(), "v");
        self.reads.set(self.reads.get() + 1);
        Err(Error::analysis(
            AnalysisKind::BigQueryRestriction,
            BODY_ERROR,
        ))
    }
}

#[test]
fn a_read_views_refusal_follows_name_resolution_and_precedes_bigquery_rules() {
    assert_cases(
        |sql| tree(&StubCatalog(FailingView::default()), sql),
        "
        SELECT a FROM v
          SAFE with function length is not supported.
        SELECT SAFE.ASCII(b'a') AS b, a FROM v
          SAFE with function length is not supported.
        SELECT a, SAFE.ASCII(b'a') AS b FROM v
          SAFE with function length is not supported.
        SELECT a FROM v JOIN (SELECT 1 AS k) ON EXISTS(SELECT 1)
          SAFE with function length is not supported.
        SELECT missing FROM v
          Unrecognized name: missing at [1:8]
        ",
    );
}

#[test]
fn statements_that_store_or_read_no_view_never_read_its_body() {
    let catalog = StubCatalog(FailingView::default());
    for sql in [
        "SELECT 1 AS a",
        "CREATE VIEW w AS SELECT a FROM v",
        "CREATE TABLE FUNCTION f() AS SELECT a FROM v",
    ] {
        analyzed_against(&catalog, sql);
    }
    assert_eq!(catalog.0.reads.get(), 0);
}

#[test]
fn a_stored_body_read_back_reports_what_its_creation_deferred() {
    let as_read = AnalyzeOptions::default().with_stored_bodies(StoredBodies::AsRead);
    let view = StubCatalog(FailingView::default());
    let error = tree_with(&view, &as_read, "CREATE VIEW w AS SELECT a FROM v").unwrap_err();
    assert_eq!(error.to_string(), BODY_ERROR);
    for (body, message) in [
        ("SELECT SAFE.LENGTH('a') AS a", BODY_ERROR),
        (
            "SELECT k FROM (SELECT 1 AS k) AS t1 JOIN (SELECT 1 AS m) AS t3 \
             ON t1.k = t3.m AND EXISTS(SELECT 1 FROM UNNEST([2, 3]) AS v)",
            "EXISTS subquery is not supported inside join predicate.",
        ),
        (
            "SELECT a FROM APPENDS((SELECT 1 AS a))",
            "CDC streams are only supported over a base table",
        ),
    ] {
        for stored in ["CREATE VIEW w AS", "CREATE TABLE FUNCTION f() AS"] {
            let sql = format!("{stored} {body}");
            tree(&SimpleCatalog::new(), &sql).unwrap();
            let error = tree_with(&SimpleCatalog::new(), &as_read, &sql).unwrap_err();
            assert_eq!(error.to_string(), message, "for `{sql}`");
        }
    }
}

#[test]
fn a_property_graph_read_back_keeps_an_edge_whose_key_type_changed() {
    let as_read = AnalyzeOptions::default().with_stored_bodies(StoredBodies::AsRead);
    let table = |name, columns: [(&str, Type); 2]| {
        SimpleTable::new(
            name,
            columns.map(|(name, ty)| Column::new(name, ty)).to_vec(),
        )
    };
    let catalog = SimpleCatalog::new()
        .with_table(table("node", [("id", Type::Int64), ("x", Type::Int64)]))
        .with_table(table("edge", [("a", Type::Int64), ("b", Type::String)]));
    let sql = "CREATE PROPERTY GRAPH g NODE TABLES (node KEY (id)) EDGE TABLES (\
               edge KEY (a, b) SOURCE KEY (a) REFERENCES node (id) \
               DESTINATION KEY (b) REFERENCES node (id))";
    assert_eq!(
        tree(&catalog, sql).unwrap_err().message(),
        "Data types and/or annotations of the referencing columns in the edge table do not match \
         those of the referenced columns in the node table"
    );
    tree_with(&catalog, &as_read, sql).unwrap();
}

// BigQuery refuses a view as a history TABLE argument, at the view's creation too, and
// answers a pipe CALL over a view with an internal error.
#[test]
fn a_history_call_over_a_view_is_unsupported() {
    let catalog = StubCatalog(FailingView::default());
    for sql in [
        "SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "CREATE VIEW w AS SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
        "CREATE VIEW w AS FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
    ] {
        let error = tree(&catalog, sql).unwrap_err();
        assert_eq!(
            error.kind(),
            ErrorKind::Unsupported,
            "for `{sql}`: {error:?}"
        );
    }
}
