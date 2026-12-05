use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{
    ACCEPTED_OUTRIGHT, analyzed_against, assert_replies_against, assert_replies_with,
    rejected_against,
};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, SimpleCatalog, Type,
    catalog::{CatalogError, StoredBodyRead, Table, TableKind},
    service::StoredBodies,
};
use std::cell::Cell;
use std::sync::Arc;

/// BigQuery's refusal of a read of a view whose body holds `SAFE.LENGTH('a')`.
const BODY_REFUSAL: &str = "SAFE with function length is not supported.";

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

/// A catalog whose view `v` refuses every read of its body.
#[derive(Default)]
struct RefusingView {
    reads: Cell<usize>,
}

impl CatalogAnswers for RefusingView {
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
        Err(Error::Analysis {
            span: None,
            position: None,
            message: BODY_REFUSAL.to_owned(),
            kind: AnalysisKind::ProductRestriction,
            context: None,
        })
    }
}

#[test]
fn a_read_views_refusal_follows_name_resolution_and_precedes_product_rules() {
    assert_replies_against(
        &StubCatalog(RefusingView::default()),
        &[
            ("SELECT a FROM v", BODY_REFUSAL),
            ("SELECT SAFE.ASCII(b'a') AS b, a FROM v", BODY_REFUSAL),
            ("SELECT a, SAFE.ASCII(b'a') AS b FROM v", BODY_REFUSAL),
            (
                "SELECT a FROM v JOIN (SELECT 1 AS k) ON EXISTS(SELECT 1)",
                BODY_REFUSAL,
            ),
            (
                "SELECT missing FROM v",
                "Unrecognized name: missing at [1:8]",
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn statements_that_store_or_read_no_view_never_read_its_body() {
    let catalog = StubCatalog(RefusingView::default());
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
fn a_stored_body_analyzed_as_read_answers_what_its_creation_deferred() {
    let as_read = AnalyzeOptions::default().with_stored_bodies(StoredBodies::AsRead);
    assert_replies_with(
        &StubCatalog(RefusingView::default()),
        &as_read,
        &[("CREATE VIEW w AS SELECT a FROM v", BODY_REFUSAL)],
        Error::bigquery_string,
    );
    let mut created = Vec::new();
    let mut read = Vec::new();
    for (body, refusal) in [
        ("SELECT SAFE.LENGTH('a') AS a", BODY_REFUSAL),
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
            created.push((format!("{stored} {body}"), ACCEPTED_OUTRIGHT));
            read.push((format!("{stored} {body}"), refusal));
        }
    }
    assert_replies_against(&SimpleCatalog::new(), &created, Error::bigquery_string);
    assert_replies_with(
        &SimpleCatalog::new(),
        &as_read,
        &read,
        Error::bigquery_string,
    );
}

// BigQuery refuses a view as a history TABLE argument, at the view's creation too, and
// answers a pipe CALL over a view with an internal error.
#[test]
fn a_history_call_over_a_view_is_unsupported() {
    let catalog = StubCatalog(RefusingView::default());
    for sql in [
        "SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "CREATE VIEW w AS SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
        "CREATE VIEW w AS FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
    ] {
        let error = rejected_against(&catalog, sql);
        assert!(error.is_unsupported(), "for `{sql}`: {error:?}");
    }
}
