//! Assertions on what analysis accepts and rejects, shared by the analyzer and graph suites.
//! Each suite's crate root provides `catalog()`, the catalog its statements resolve against.
#![allow(dead_code, reason = "each suite uses a different subset")]

use bigquerysql::{AnalyzeOptions, Catalog, Error, analyze_with, resolved as r};

pub(crate) use crate::well_formed::{analyzed_against, assert_well_formed};

/// The expected outcome of a statement that resolves to a well-formed tree.
pub(crate) const ACCEPTED: &str = "accepted";

/// The debug string of the well-formed tree `sql` resolves to against `catalog`.
pub(crate) fn tree(catalog: &dyn Catalog, sql: &str) -> Result<String, Error> {
    let statement = bigquerysql::analyze(sql, catalog)?.into_statement();
    assert_well_formed(sql, &statement);
    Ok(statement.debug_string())
}

/// Resolves `sql` against the suite's catalog into a well-formed tree.
#[track_caller]
pub(crate) fn analyzed(sql: &str) -> r::Statement {
    analyzed_against(&crate::catalog(), sql)
}

/// The error analyzing `sql` against the suite's catalog fails with.
#[track_caller]
pub(crate) fn rejected(sql: &str) -> Error {
    rejected_against(&crate::catalog(), sql)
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

/// Checks each `(sql, outcome)` row against the suite's catalog: the outcome is [`ACCEPTED`],
/// or the error as BigQuery prints it, `message at [line:column]` when positioned.
#[track_caller]
pub(crate) fn assert_outcomes<S: AsRef<str>, E: AsRef<str>>(cases: &[(S, E)]) {
    assert_outcomes_against(&crate::catalog(), cases);
}

#[track_caller]
pub(crate) fn assert_outcomes_against<S: AsRef<str>, E: AsRef<str>>(
    catalog: &dyn Catalog,
    cases: &[(S, E)],
) {
    assert_outcomes_with(catalog, &AnalyzeOptions::default(), cases);
}

#[track_caller]
pub(crate) fn assert_outcomes_with<S: AsRef<str>, E: AsRef<str>>(
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    cases: &[(S, E)],
) {
    let mut mismatches = String::new();
    for (sql, expected) in cases {
        let (sql, expected) = (sql.as_ref(), expected.as_ref());
        let outcome = match analyze_with(sql, catalog, options) {
            Ok(analysis) => {
                assert_well_formed(sql, analysis.statement());
                ACCEPTED.to_string()
            }
            Err(error) => error.to_string(),
        };
        if outcome != expected {
            mismatches += &format!("\n`{sql}`\n  expected: {expected:?}\n  got:      {outcome:?}");
        }
    }
    assert!(mismatches.is_empty(), "unexpected outcomes:{mismatches}");
}
