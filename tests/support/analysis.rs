//! Analysis into well-formed trees, shared by the analyzer and graph suites.
//! Each suite's crate root provides `catalog()`, the catalog its statements resolve against.
#![allow(dead_code, reason = "each suite uses a different subset")]

use bigquerysql::{AnalyzeOptions, Catalog, Error, analyze_with, resolved as r};

use crate::cases::mismatches;
pub(crate) use crate::well_formed::{analyzed_against, assert_well_formed};

/// The debug string of the well-formed tree `sql` resolves to against `catalog`.
pub(crate) fn tree(catalog: &dyn Catalog, sql: &str) -> Result<String, Error> {
    tree_with(catalog, &AnalyzeOptions::default(), sql)
}

pub(crate) fn tree_with(
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    sql: &str,
) -> Result<String, Error> {
    let analysis = analyze_with(sql, catalog, options)?;
    assert_well_formed(sql, analysis.statement());
    let mut tree = analysis.statement().debug_string();
    for warning in analysis.deprecation_warnings() {
        tree += &format!("  warning: {warning}\n");
    }
    Ok(tree)
}

/// Resolves `sql` against the suite's catalog into a well-formed tree.
#[track_caller]
pub(crate) fn analyzed(sql: &str) -> r::Statement {
    analyzed_against(&crate::catalog(), sql)
}

/// Checks cases written in a test, all indented by the same margin.
#[track_caller]
pub(crate) fn assert_cases(run: impl Fn(&str) -> Result<String, Error>, cases: &str) {
    let first = cases.lines().find(|line| !line.is_empty());
    let margin = first.map_or(0, |line| line.len() - line.trim_start().len());
    let cases: Vec<&str> = cases
        .lines()
        .map(|line| line.get(margin..).unwrap_or(""))
        .collect();
    let file = std::panic::Location::caller().to_string();
    let found = mismatches(&file, &cases.join("\n"), run);
    assert!(found.is_empty(), "{}", found.join("\n"));
}
