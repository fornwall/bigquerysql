use super::catalog_stub::{CatalogAnswers, StubCatalog};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Column, ParsedIn, SimpleTable, Type,
    catalog::{
        CatalogError, CatalogFailure, DdlOptionEvaluation, MaterializedViewPredicate, Table,
        TableSnapshot, TableSnapshotReading,
    },
    resolved as r,
};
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

impl CatalogAnswers for FailingCatalog {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.check(CallSite::Table)?;
        Ok(Arc::new(SimpleTable::new(
            "t",
            vec![Column::new("x", Type::Int64)],
        )))
    }

    fn read_table_snapshot(
        &self,
        _snapshot: &TableSnapshot<'_>,
    ) -> Result<TableSnapshotReading, CatalogError> {
        self.check(CallSite::Snapshot)?;
        Ok(TableSnapshotReading::NotEvaluated)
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
            let catalog = StubCatalog(FailingCatalog { site, failure });
            let parsed = bigquerysql::parse(sql).unwrap();
            bigquerysql::service::analyze_request(
                ParsedIn::new(&parsed, sql),
                &catalog,
                &AnalyzeOptions::default(),
            )
            .unwrap_err()
        };
        let first_error = analyze(first.clone());
        let second_error = analyze(second);
        assert_eq!(
            first_error.analysis_kind(),
            Some(AnalysisKind::CatalogFailure),
            "for `{sql}`: {first_error}"
        );
        assert_eq!(first_error.message(), second_error.message(), "for `{sql}`");
        assert_ne!(first_error, second_error, "for `{sql}`");
        let mut clone = first_error.clone();
        drop(first_error);
        let bigquerysql::Error::Analysis { message, .. } = &mut clone else {
            unreachable!()
        };
        *message = "caller failure with additional context".to_owned();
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
