use super::data_movement::Evaluates;
use super::*;
use bigquerysql::ErrorKind;
use bigquerysql::catalog::ConstantEvaluation;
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
            ErrorKind::Analysis(AnalysisKind::InvalidValue),
            None,
            UPPER_KEY
        )
    );
}

/// Evaluates every computed option to one label, of which a `None` is NULL.
fn one_label(key: Option<&str>, value: Option<&str>) -> Evaluates {
    let text =
        |text: Option<&str>| text.map_or(r::Value::Null, |text| r::Value::String(text.into()));
    let label = r::Value::Struct(vec![text(key), text(value)]);
    Evaluates(ConstantEvaluation::Evaluated(r::Value::Array(vec![label])))
}

#[test]
fn a_computed_label_value_is_checked_once_the_catalog_evaluates_it() {
    // BigQuery evaluates each value; a NULL key or value is empty.
    let cases = [
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=IF(TRUE, [('A','b')], NULL))",
            one_label(Some("A"), Some("b")),
            UPPER_KEY,
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[(CAST(NULL AS STRING),'b')])",
            one_label(None, Some("b")),
            "Label key \"\" has invalid characters.",
        ),
        (
            "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('A',CAST(NULL AS STRING))])",
            one_label(Some("A"), None),
            UPPER_KEY,
        ),
    ];
    for (sql, catalog, message) in cases {
        let error = request(sql, &catalog).unwrap_err();
        assert_eq!(error.to_string(), message, "for `{sql}`");
        // Without an evaluating catalog the value passes unchecked.
        tree(&super::catalog(), sql).unwrap();
    }
    let accepted = request(
        "CREATE TABLE zz_lp (a INT64) OPTIONS(labels=[('a',CAST(NULL AS STRING))])",
        &one_label(Some("a"), None),
    );
    assert!(accepted.is_ok(), "{accepted:?}");
}
