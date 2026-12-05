use bigquerysql::{AnalyzeOptions, Catalog, Error, analyze_with};

use crate::well_formed::assert_well_formed;

pub(crate) const ACCEPTED_OUTRIGHT: &str = "accepted outright";

pub(crate) type Render = fn(&Error) -> String;

pub(crate) fn upstream(error: &Error) -> String {
    error.upstream_string()
}

pub(crate) fn service(error: &Error) -> String {
    error.bigquery_string()
}

pub(crate) fn message(error: &Error) -> String {
    error.message().to_string()
}

#[track_caller]
pub(crate) fn rejected_against(catalog: &dyn Catalog, sql: &str) -> Error {
    rejected_with(catalog, sql, &AnalyzeOptions::default())
}

#[track_caller]
pub(crate) fn rejected_with(catalog: &dyn Catalog, sql: &str, options: &AnalyzeOptions) -> Error {
    analyze_with(sql, catalog, options)
        .err()
        .unwrap_or_else(|| panic!("`{sql}` should be rejected"))
}

#[track_caller]
pub(crate) fn assert_messages<S: AsRef<str>>(cases: &[(S, &str)]) {
    assert_replies_against(&crate::catalog(), cases, "", message);
}

#[track_caller]
pub(crate) fn assert_service_replies_with_evidence<S: AsRef<str>>(
    cases: &[(S, &str)],
    evidence: &str,
) {
    assert_replies_against(&crate::catalog(), cases, evidence, service);
}

#[track_caller]
pub(crate) fn assert_upstream_replies<S: AsRef<str>>(cases: &[(S, &str)]) {
    assert_upstream_replies_with_evidence(cases, "");
}

#[track_caller]
pub(crate) fn assert_upstream_replies_with_evidence<S: AsRef<str>>(
    cases: &[(S, &str)],
    evidence: &str,
) {
    assert_replies_against(&crate::catalog(), cases, evidence, upstream);
}

#[track_caller]
pub(crate) fn assert_replies_against<S: AsRef<str>>(
    catalog: &dyn Catalog,
    cases: &[(S, &str)],
    evidence: &str,
    render: Render,
) {
    assert_replies_with(catalog, &AnalyzeOptions::default(), cases, evidence, render);
}

#[track_caller]
pub(crate) fn assert_replies_with<S: AsRef<str>>(
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    cases: &[(S, &str)],
    evidence: &str,
    render: Render,
) {
    let separator = if evidence.is_empty() { "" } else { "\n" };
    for (sql, reply) in cases {
        let sql = sql.as_ref();
        let got = match analyze_with(sql, catalog, options) {
            Ok(analysis) => {
                assert_well_formed(sql, analysis.statement());
                ACCEPTED_OUTRIGHT.to_string()
            }
            Err(error) => render(&error),
        };
        assert_eq!(got, *reply, "{evidence}{separator}for `{sql}`");
    }
}
