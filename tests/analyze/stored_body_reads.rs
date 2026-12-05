use super::catalog_stub::{CatalogAnswers, StubCatalog};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, Error, SimpleCatalog, Type, analyze, analyze_with,
    catalog::{CatalogError, StoredBodyRead, Table, TableKind},
    service::StoredBodies,
};
use std::cell::Cell;
use std::sync::Arc;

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

fn refusal(sql: &str, options: &AnalyzeOptions) -> Option<String> {
    let catalog = StubCatalog(RefusingView::default());
    analyze_with(sql, &catalog, options)
        .err()
        .map(|error| error.bigquery_string())
}

#[test]
fn a_read_view_bodys_refusal_outranks_the_reading_statements_own_product_rules() {
    for sql in [
        "SELECT a FROM v",
        "SELECT SAFE.ASCII(b'a') AS b, a FROM v",
        "SELECT a, SAFE.ASCII(b'a') AS b FROM v",
        "SELECT a FROM v JOIN (SELECT 1 AS k) ON EXISTS(SELECT 1)",
    ] {
        assert_eq!(
            refusal(sql, &AnalyzeOptions::default()).as_deref(),
            Some(BODY_REFUSAL),
            "real_bigquery dry runs of 2026-09-24 over a view whose body holds \
             SAFE.LENGTH('a') answered the body's refusal: {sql}",
        );
    }
}

#[test]
fn the_reading_statements_name_resolution_outranks_a_read_view_bodys_refusal() {
    assert_eq!(
        refusal("SELECT missing FROM v", &AnalyzeOptions::default()).as_deref(),
        Some("Unrecognized name: missing at [1:8]"),
        "real_bigquery dry run of 2026-09-24 over a view whose body holds SAFE.LENGTH('a')",
    );
}

#[test]
fn a_statement_storing_a_body_does_not_read_the_views_it_reads() {
    let catalog = StubCatalog(RefusingView::default());
    for sql in [
        "CREATE VIEW w AS SELECT a FROM v",
        "CREATE TABLE FUNCTION f() AS SELECT a FROM v",
    ] {
        analyze(sql, &catalog).unwrap_or_else(|error| {
            panic!(
                "real_bigquery created a view and a table function reading a view whose body \
                 refuses its reads, 2026-09-24: {sql}: {error:?}"
            )
        });
    }
    assert_eq!(catalog.0.reads.get(), 0);
}

#[test]
fn a_statement_that_reads_no_stored_body_asks_the_catalog_nothing() {
    let catalog = StubCatalog(RefusingView::default());
    analyze("SELECT 1 AS a", &catalog).expect("reads no view");
    assert_eq!(catalog.0.reads.get(), 0);
}

#[test]
fn a_stored_body_analyzed_as_read_answers_what_its_creation_stood_down() {
    let as_read = AnalyzeOptions::default().with_stored_bodies(StoredBodies::AsRead);
    let catalog = StubCatalog(RefusingView::default());
    assert_eq!(
        analyze_with("CREATE VIEW w AS SELECT a FROM v", &catalog, &as_read)
            .err()
            .map(|error| error.bigquery_string())
            .as_deref(),
        Some(BODY_REFUSAL),
    );
    for (body, read) in [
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
            let sql = format!("{stored} {body}");
            analyze(&sql, &SimpleCatalog::new())
                .unwrap_or_else(|error| panic!("{sql} is created: {error:?}"));
            assert_eq!(
                analyze_with(&sql, &SimpleCatalog::new(), &as_read)
                    .err()
                    .map(|error| error.bigquery_string())
                    .as_deref(),
                Some(read),
                "real_bigquery refused a read of this body, 2026-09-24: {sql}",
            );
        }
    }
}

#[test]
fn a_history_call_over_a_view_is_unported_in_a_query_and_a_stored_body() {
    let catalog = StubCatalog(RefusingView::default());
    for sql in [
        "SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "CREATE VIEW w AS SELECT a FROM APPENDS(TABLE v, NULL, NULL)",
        "FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
        "CREATE VIEW w AS FROM v |> CALL APPENDS(NULL, NULL) |> SELECT a",
    ] {
        let error = analyze(sql, &catalog).expect_err(
            "real_bigquery, 2026-09-24: a TABLE argument naming a view is refused as \
             `Change history are not supported on <project>:<dataset>.<view>`, at a view's \
             creation too, and a pipe CALL over a view read answers an internal error",
        );
        assert!(error.is_unsupported(), "{sql}: {error:?}");
    }
}
