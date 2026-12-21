use super::*;
use super::{
    catalog_stub::{CatalogAnswers, StubCatalog},
    tree,
};
use bigquerysql::ErrorKind;
use bigquerysql::catalog::{CatalogError, DdlOptionEvaluation};
use bigquerysql::resolved as r;

const UPPER_KEY: &str = "Label key \"A\" has invalid characters.";

#[test]
fn a_refused_label_is_an_invalid_value() {
    // Measured 2026-12-06: the dry run's reason is `invalid`, not `invalidQuery`, and a script
    // step reports `Invalid value: Label key "A" has invalid characters. at [1:7]`.
    let error = tree(
        &catalog(),
        "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A','b')])",
    )
    .unwrap_err();
    assert_eq!(
        (error.kind(), error.span(), error.message()),
        (
            ErrorKind::Analysis(AnalysisKind::InvalidOptionValue),
            None,
            UPPER_KEY
        )
    );
}

/// Evaluates every computed DDL option to one label whose key and value are given, `None`
/// standing for `NULL`.
struct EvaluatesToOneLabel(Option<&'static str>, Option<&'static str>);

impl CatalogAnswers for EvaluatesToOneLabel {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn evaluate_ddl_option(&self, _value: &r::Expr) -> Result<DdlOptionEvaluation, CatalogError> {
        let text =
            |text: Option<&str>| text.map_or(r::Value::Null, |text| r::Value::String(text.into()));
        Ok(DdlOptionEvaluation::Evaluated(r::Value::Array(vec![
            r::Value::Struct(vec![text(self.0), text(self.1)]),
        ])))
    }
}

#[test]
fn a_computed_label_value_is_checked_once_the_catalog_evaluates_it() {
    // BigQuery evaluates each value; a NULL key or value is empty.
    let cases = [
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=IF(TRUE, [('A','b')], NULL))",
            EvaluatesToOneLabel(Some("A"), Some("b")),
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[(CAST(NULL AS STRING),'b')])",
            EvaluatesToOneLabel(None, Some("b")),
            "Label key \"\" has invalid characters.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A',CAST(NULL AS STRING))])",
            EvaluatesToOneLabel(Some("A"), None),
            UPPER_KEY,
        ),
    ];
    for (sql, catalog, message) in cases {
        let error = request(sql, &StubCatalog(catalog)).unwrap_err();
        assert_eq!(error.to_string(), message, "for `{sql}`");
        // Without an evaluating catalog the value passes unchecked.
        tree(&super::catalog(), sql).unwrap();
    }
    let accepted = request(
        "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a',CAST(NULL AS STRING))])",
        &StubCatalog(EvaluatesToOneLabel(Some("a"), None)),
    );
    assert!(accepted.is_ok(), "{accepted:?}");
}
